//! Métricas de Finanzas: lo que se pagó en los últimos meses y lo que se
//! espera pagar en los próximos, por tipo de gasto y en pesos.
//!
//! - Lo pagado sale de los gastos de cada mes, por el día en que se pagaron.
//! - Lo que falta del mes actual y lo de los meses que vienen:
//!   - las cuotas de tarjeta y de préstamo, exactas, cada una en su mes (las
//!     atrasadas, en el mes actual);
//!   - los servicios y los impuestos de cada tarjeta, estimados con el
//!     promedio de sus últimos tres pagos;
//!   - los otros gastos, estimados con el promedio de los últimos tres meses
//!     completos que tienen gastos.
//!
//! Las estimaciones van marcadas y no salen de esta vista: Pagos y el
//! Resumen nunca muestran el importe de un servicio antes de pagarlo.

use std::collections::{BTreeMap, HashMap};

use rusqlite::Connection;
use serde::{Deserialize, Serialize};

use crate::finance::{add_months, current_month, format_cents, month_label, month_range, month_short, read, FinanceCommandResult, FinanceContext};
use crate::finance_model::{self as model, cents, Movement, PurchaseState};

/// Months shown before the current one, and after it.
const PAST_MONTHS: i32 = 5;
const NEXT_MONTHS: i32 = 3;
/// How many payments, or complete months, an estimate averages.
const AVERAGE_OF: usize = 3;
const PESOS: &str = "ARS";

/// A kind of expense: each one is a series of the chart.
#[derive(Debug, Clone, Copy, Serialize, PartialEq, Eq, PartialOrd, Ord, Hash)]
#[serde(rename_all = "kebab-case")]
pub enum ExpenseKind {
    Cards,
    Loans,
    Services,
    CardTaxes,
    Other,
}

impl ExpenseKind {
    const ALL: [ExpenseKind; 5] = [ExpenseKind::Cards, ExpenseKind::Loans, ExpenseKind::Services, ExpenseKind::CardTaxes, ExpenseKind::Other];

    fn label(self) -> &'static str {
        match self {
            ExpenseKind::Cards => "Tarjetas",
            ExpenseKind::Loans => "Préstamos",
            ExpenseKind::Services => "Servicios",
            ExpenseKind::CardTaxes => "Impuestos de tarjetas",
            ExpenseKind::Other => "Otros gastos",
        }
    }

    /// Installments are known; the rest is an estimate.
    fn estimated(self) -> bool {
        matches!(self, ExpenseKind::Services | ExpenseKind::CardTaxes | ExpenseKind::Other)
    }

    fn of(movement: &Movement) -> ExpenseKind {
        if movement.card_purchase_id.is_some() {
            ExpenseKind::Cards
        } else if movement.loan_id.is_some() {
            ExpenseKind::Loans
        } else if movement.service_id.is_some() {
            ExpenseKind::Services
        } else if movement.card_id.is_some() {
            ExpenseKind::CardTaxes
        } else {
            ExpenseKind::Other
        }
    }
}

#[derive(Debug, Clone, Serialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct MetricsSeries {
    pub key: ExpenseKind,
    pub label: &'static str,
}

#[derive(Debug, Clone, Serialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct MetricsValue {
    pub key: ExpenseKind,
    /// Paid in the month, by the day of the payment.
    pub paid: String,
    /// Still to pay in the month: installments, or an estimate.
    pub expected: String,
    /// `expected` is an estimate (services, card taxes, other expenses).
    pub estimated: bool,
}

#[derive(Debug, Clone, Serialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct MetricsMonth {
    pub month: String,
    /// «dic 26».
    pub label: String,
    /// «diciembre 2026».
    pub long_label: String,
    pub current: bool,
    /// After the current month: only what is expected.
    pub projected: bool,
    pub values: Vec<MetricsValue>,
    pub paid: String,
    pub expected: String,
    /// Paid and expected.
    pub total: String,
    /// Something of `expected` is an estimate.
    pub estimated: bool,
}

/// One kind of expense in short: what it costs a month and what comes next.
#[derive(Debug, Clone, Serialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct KindSummary {
    pub key: ExpenseKind,
    pub label: &'static str,
    /// Paid a month, on average, in the last complete months with expenses.
    pub average: String,
    /// Expected next month.
    pub next: String,
    pub next_estimated: bool,
}

#[derive(Debug, Clone, Serialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct Metrics {
    pub current_month: String,
    pub series: Vec<MetricsSeries>,
    pub months: Vec<MetricsMonth>,
    pub kinds: Vec<KindSummary>,
    /// Paid a month, on average, in all.
    pub average: String,
    /// Expected next month, in all.
    pub next: String,
    pub next_estimated: bool,
    /// How the figures are made, to show under the chart.
    pub notes: Vec<String>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MetricsPayload {
    pub context: FinanceContext,
}

pub fn finance_metrics(app: crate::host::AppHandle, payload: MetricsPayload) -> FinanceCommandResult<Metrics> {
    read(&app, &payload.context, |connection| metrics(connection, &current_month()))
}

type Amounts = BTreeMap<ExpenseKind, i128>;

/// The average of the last payments of each thing (a service, a card's
/// taxes), in pesos: what a payment of it costs, more or less.
fn last_payments_average(connection: &Connection, column: &str, month_column: &str) -> FinanceCommandResult<HashMap<String, i128>> {
    let mut statement = connection.prepare(&format!(
        "SELECT {column}, amount FROM finance_movements WHERE {column} IS NOT NULL AND currency=?1 ORDER BY {month_column} DESC, date DESC, created_at DESC"
    ))?;
    let rows = statement.query_map([PESOS], |row| Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?)))?.collect::<Result<Vec<_>, _>>()?;
    let mut last: HashMap<String, Vec<i128>> = HashMap::new();
    for (id, amount) in rows {
        let amounts = last.entry(id).or_default();
        if amounts.len() < AVERAGE_OF {
            amounts.push(cents(&amount));
        }
    }
    Ok(last.into_iter().map(|(id, amounts)| (id, amounts.iter().sum::<i128>() / amounts.len() as i128)).collect())
}

/// What a month is expected to cost on top of what is paid: the unpaid
/// installments due (and, in the current month, the late ones), the
/// estimates of the services and card taxes not paid yet, and the other
/// expenses that the average says are still to come.
struct Expected<'a> {
    purchases: &'a [PurchaseState],
    loans: &'a [model::LoanState],
    taxes: &'a [Movement],
    cards: &'a [model::Named],
    services: &'a HashMap<String, i128>,
    card_taxes: &'a HashMap<String, i128>,
    other: i128,
}

impl Expected<'_> {
    fn of(&self, connection: &Connection, month: &str, current: bool, paid_other: i128) -> FinanceCommandResult<Amounts> {
        let mut amounts = Amounts::new();
        let mut add = |kind: ExpenseKind, amount: i128| *amounts.entry(kind).or_default() += amount;
        for card in self.cards {
            for installment in model::card_installments(self.purchases, &card.id, month).into_iter().filter(|installment| installment.paid.is_none() && installment.currency == PESOS) {
                add(ExpenseKind::Cards, cents(&installment.amount));
            }
            if model::card_taxes_of(self.purchases, self.taxes, &card.id, month).is_some_and(|taxes| taxes.paid.is_none()) {
                add(ExpenseKind::CardTaxes, self.card_taxes.get(&card.id).copied().unwrap_or(0));
            }
        }
        for state in self.loans.iter().filter(|state| state.loan.currency == PESOS) {
            let due = state.installment_of(month).filter(|installment| installment.paid.is_none());
            let late = if current { state.unpaid_before(month) } else { Vec::new() };
            for installment in due.into_iter().chain(late) {
                add(ExpenseKind::Loans, cents(&installment.amount));
            }
        }
        for service in model::services_of_month(connection, month)?.into_iter().filter(|service| service.paid.is_none()) {
            add(ExpenseKind::Services, self.services.get(&service.service.id).copied().unwrap_or(0));
        }
        add(ExpenseKind::Other, (self.other - paid_other).max(0));
        Ok(amounts)
    }
}

pub(crate) fn metrics(connection: &Connection, current: &str) -> FinanceCommandResult<Metrics> {
    let first = add_months(current, -PAST_MONTHS);
    let (from, _) = month_range(&first).unwrap_or_default();
    let (_, to) = month_range(current).unwrap_or_default();

    // What was paid, by month and kind, in pesos.
    let mut paid: BTreeMap<String, Amounts> = BTreeMap::new();
    for movement in model::movements_between(connection, &from, &to)?.iter().filter(|movement| movement.kind == "expense" && movement.currency == PESOS) {
        let month = movement.date.get(0..7).unwrap_or_default().to_string();
        *paid.entry(month).or_default().entry(ExpenseKind::of(movement)).or_default() += cents(&movement.amount);
    }

    // The averages: the last complete months that have expenses.
    let complete = (1..=AVERAGE_OF as i32).map(|back| add_months(current, -back)).filter(|month| paid.contains_key(month)).collect::<Vec<_>>();
    let average_of = |kind: ExpenseKind| -> i128 {
        if complete.is_empty() {
            return 0;
        }
        complete.iter().map(|month| paid.get(month).and_then(|amounts| amounts.get(&kind)).copied().unwrap_or(0)).sum::<i128>() / complete.len() as i128
    };

    let purchases = model::purchase_states(connection)?;
    let loans = model::loan_states(connection)?;
    let taxes = model::card_taxes_payments(connection)?;
    let cards = model::list_cards(connection)?;
    let services = last_payments_average(connection, "service_id", "service_month")?;
    let card_taxes = last_payments_average(connection, "card_id", "card_month")?;
    let expected = Expected { purchases: &purchases, loans: &loans, taxes: &taxes, cards: &cards, services: &services, card_taxes: &card_taxes, other: average_of(ExpenseKind::Other) };

    let mut months = Vec::new();
    for offset in -PAST_MONTHS..=NEXT_MONTHS {
        let month = add_months(current, offset);
        let paid_here = paid.get(&month).cloned().unwrap_or_default();
        let expected_here = if offset < 0 {
            Amounts::new()
        } else {
            let paid_other = paid_here.get(&ExpenseKind::Other).copied().unwrap_or(0);
            // A later month assumes the installments before it paid in their months.
            let projected_purchases = model::purchases_in(purchases.clone(), &month);
            let projected_loans = model::loans_in(loans.clone(), &month);
            Expected { purchases: &projected_purchases, loans: &projected_loans, ..expected }.of(connection, &month, offset == 0, paid_other)?
        };
        months.push(metrics_month(&month, offset, &paid_here, &expected_here));
    }

    let next = months.iter().find(|month| month.projected).cloned();
    let value_of = |month: &Option<MetricsMonth>, kind: ExpenseKind| month.as_ref().and_then(|month| month.values.iter().find(|value| value.key == kind).cloned());
    let kinds = ExpenseKind::ALL
        .iter()
        .map(|kind| {
            let next_value = value_of(&next, *kind);
            KindSummary {
                key: *kind,
                label: kind.label(),
                average: format_cents(average_of(*kind)),
                next: next_value.as_ref().map_or_else(|| "0.00".to_string(), |value| format_cents(cents(&value.paid) + cents(&value.expected))),
                next_estimated: next_value.is_some_and(|value| value.estimated),
            }
        })
        .collect::<Vec<_>>();
    let unknown = model::list_services(connection)?.iter().any(|service| !services.contains_key(&service.id));
    Ok(Metrics {
        current_month: current.to_string(),
        series: ExpenseKind::ALL.iter().map(|kind| MetricsSeries { key: *kind, label: kind.label() }).collect(),
        average: format_cents(kinds.iter().map(|kind| cents(&kind.average)).sum()),
        next: next.as_ref().map_or_else(|| "0.00".to_string(), |month| month.total.clone()),
        next_estimated: next.as_ref().is_some_and(|month| month.estimated),
        notes: notes(complete.len(), unknown),
        months,
        kinds,
    })
}

fn metrics_month(month: &str, offset: i32, paid: &Amounts, expected: &Amounts) -> MetricsMonth {
    let values = ExpenseKind::ALL
        .iter()
        .map(|kind| {
            let expected = expected.get(kind).copied().unwrap_or(0);
            MetricsValue {
                key: *kind,
                paid: format_cents(paid.get(kind).copied().unwrap_or(0)),
                expected: format_cents(expected),
                estimated: expected > 0 && kind.estimated(),
            }
        })
        .collect::<Vec<_>>();
    let paid_total: i128 = paid.values().sum();
    let expected_total: i128 = expected.values().sum();
    MetricsMonth {
        month: month.to_string(),
        label: month_short(month),
        long_label: month_label(month),
        current: offset == 0,
        projected: offset > 0,
        estimated: values.iter().any(|value| value.estimated),
        values,
        paid: format_cents(paid_total),
        expected: format_cents(expected_total),
        total: format_cents(paid_total + expected_total),
    }
}

fn notes(complete_months: usize, unknown_services: bool) -> Vec<String> {
    let mut notes = vec![
        "En pesos: lo que está en dólares no entra.".to_string(),
        "Lo que viene: las cuotas de tarjetas y préstamos son las que vencen cada mes; los servicios y los impuestos de las tarjetas se estiman con el promedio de sus últimos 3 pagos.".to_string(),
    ];
    notes.push(match complete_months {
        0 => "Los otros gastos todavía no se estiman: no hay meses completos con gastos.".to_string(),
        1 => "Los otros gastos se estiman con el último mes completo.".to_string(),
        months => format!("Los otros gastos se estiman con el promedio de los últimos {months} meses completos."),
    });
    if unknown_services {
        notes.push("Un servicio que nunca se pagó en pesos no tiene estimación todavía.".to_string());
    }
    notes
}
