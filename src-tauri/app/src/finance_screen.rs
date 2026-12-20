//! Lo que muestran las pestañas de Finanzas (web y app de Android), ya
//! calculado: la pantalla solo lo dibuja.
//!
//! - `finance_overview`: el Resumen del mes (saldo, ritmo, lo que falta
//!   pagar, categorías con presupuesto, seis meses, deudas, ahorro).
//! - `finance_payments`: Pagos del mes (servicios, tarjetas, préstamos).
//! - `finance_movements` y `finance_search`: el mes o todo el historial.
//! - `finance_savings`: las reservas, el dólar y sus movimientos.

use std::collections::{BTreeMap, HashMap};

use rusqlite::Connection;
use serde::{Deserialize, Serialize};

use crate::finance::{
    add_months, current_month, day_label, days_in_month, format_cents, month_label, month_range, month_short, read, today,
    valid_month, FinanceCommandError, FinanceCommandResult, FinanceContext, CATEGORY_SALARY,
};
use crate::finance_budgets::{self as budgets, BudgetAlert, BudgetRow};
use crate::finance_model::{self as model, cents, Category, LoanInstallment, Movement, Named, PurchaseState};

#[derive(Debug, Clone, Serialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct Money {
    pub currency: String,
    pub amount: String,
}

fn money_list(totals: &BTreeMap<String, i128>) -> Vec<Money> {
    let mut list = totals
        .iter()
        .filter(|(_, amount)| **amount != 0)
        .map(|(currency, amount)| Money { currency: currency.clone(), amount: format_cents(*amount) })
        .collect::<Vec<_>>();
    // Pesos first.
    list.sort_by_key(|money| money.currency != "ARS");
    list
}

/// Two sums by currency, added.
fn sum_maps(a: &BTreeMap<String, i128>, b: &BTreeMap<String, i128>) -> BTreeMap<String, i128> {
    let mut total = a.clone();
    for (currency, amount) in b {
        *total.entry(currency.clone()).or_default() += amount;
    }
    total
}

fn check_month(month: &str) -> FinanceCommandResult<()> {
    if valid_month(month) {
        Ok(())
    } else {
        Err(FinanceCommandError::invalid("El mes no es válido."))
    }
}

#[derive(Debug, Clone, Serialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct MonthNav {
    pub month: String,
    pub label: String,
    pub previous: String,
    pub next: String,
    pub is_current: bool,
    /// A month after the current one: its installments, debts and totals
    /// assume each installment before it is paid in its own month.
    pub projected: bool,
}

fn nav(month: &str) -> MonthNav {
    MonthNav {
        month: month.to_string(),
        label: month_label(month),
        previous: add_months(month, -1),
        next: add_months(month, 1),
        is_current: month == current_month(),
        projected: model::is_projected(month),
    }
}

// ---------------------------------------------------------------------------
// Movement rows
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Serialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct MovementRow {
    pub id: String,
    /// `expense` or `income`.
    pub kind: String,
    pub name: String,
    pub category_id: Option<String>,
    pub category: Option<String>,
    pub amount: String,
    pub currency: String,
    pub date: String,
    /// What it pays: «Visa · Hogar», «Préstamo», «Servicio de noviembre 2026».
    pub detail: Option<String>,
    /// `card`, `loan`, `service` or `salary`.
    pub tag: Option<&'static str>,
}

/// What rows need from the rest of Finanzas.
struct Names {
    categories: HashMap<String, String>,
    cards: HashMap<String, String>,
    /// The card of each purchase.
    purchases: HashMap<String, String>,
    loans: std::collections::HashSet<String>,
}

fn names(connection: &Connection) -> rusqlite::Result<Names> {
    let to_map = |list: Vec<Named>| list.into_iter().map(|item| (item.id, item.name)).collect::<HashMap<_, _>>();
    Ok(Names {
        categories: model::list_categories(connection)?.into_iter().map(|category| (category.id, category.name)).collect(),
        cards: to_map(model::list_cards(connection)?),
        purchases: model::list_purchases(connection)?.into_iter().map(|purchase| (purchase.id, purchase.card_id)).collect(),
        loans: model::list_loans(connection)?.into_iter().map(|loan| loan.id).collect(),
    })
}

fn row(movement: &Movement, names: &Names) -> MovementRow {
    let category = movement.category_id.as_ref().and_then(|id| names.categories.get(id)).cloned();
    // The name of a payment already says which installment it is.
    let (detail, tag) = if let Some(card_id) = movement.card_purchase_id.as_ref().and_then(|id| names.purchases.get(id)) {
        let card = names.cards.get(card_id).cloned().unwrap_or_default();
        (Some(category.as_ref().map_or(card.clone(), |category| format!("{card} · {category}"))), Some("card"))
    } else if movement.loan_id.as_ref().is_some_and(|id| names.loans.contains(id)) {
        (Some("Préstamo".to_string()), Some("loan"))
    } else if movement.service_id.is_some() {
        (movement.service_month.as_deref().map(|month| format!("Servicio de {}", month_label(month))), Some("service"))
    } else if let (Some(card_id), Some(month)) = (&movement.card_id, &movement.card_month) {
        let card = names.cards.get(card_id).cloned().unwrap_or_default();
        (Some(format!("{card} · resumen de {}", month_label(month))), Some("card"))
    } else if movement.kind == "income" && movement.category_id.as_deref() == Some(CATEGORY_SALARY.0) {
        (None, Some("salary"))
    } else {
        (None, None)
    };
    MovementRow {
        id: movement.id.clone(),
        kind: movement.kind.clone(),
        name: movement.name.clone(),
        category_id: movement.category_id.clone(),
        category,
        amount: movement.amount.clone(),
        currency: movement.currency.clone(),
        date: movement.date.clone(),
        detail,
        tag,
    }
}

fn month_movements(connection: &Connection, month: &str) -> FinanceCommandResult<Vec<Movement>> {
    let (from, to) = month_range(month).ok_or_else(|| FinanceCommandError::invalid("El mes no es válido."))?;
    Ok(model::movements_between(connection, &from, &to)?)
}

fn totals_of<'a>(movements: impl Iterator<Item = &'a Movement>) -> BTreeMap<String, i128> {
    let mut totals = BTreeMap::new();
    for movement in movements {
        *totals.entry(movement.currency.clone()).or_insert(0) += cents(&movement.amount);
    }
    totals
}

// ---------------------------------------------------------------------------
// Overview
// ---------------------------------------------------------------------------

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MonthPayload {
    pub context: FinanceContext,
    pub month: String,
}

#[derive(Debug, Clone, Serialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct Balance {
    pub currency: String,
    pub income: String,
    pub salary: String,
    pub other_income: String,
    pub expenses: String,
    /// What went to savings, net of what came back.
    pub saved: String,
    /// Income minus expenses minus savings.
    pub left: String,
    /// Share of the income that was spent.
    pub spent_percent: Option<f64>,
    /// Share of the income that was saved.
    pub saved_percent: Option<f64>,
    pub previous_expenses: String,
    /// How much more (or less) was spent than the month before, in percent.
    pub expenses_change: Option<f64>,
}

/// How the month's spending goes, in pesos.
#[derive(Debug, Clone, Serialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct Pace {
    pub days_elapsed: u32,
    pub days_in_month: u32,
    pub daily_average: String,
    /// At this pace, what the month ends spending (only the current month).
    pub projected: Option<String>,
    pub expense_count: usize,
    pub biggest: Option<MovementRow>,
}

/// Something to pay in the month.
#[derive(Debug, Clone, Serialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct Commitment {
    /// `service`, `card`, `card-taxes` (the taxes of a card's summary) or `loan`.
    pub kind: &'static str,
    pub id: String,
    pub title: String,
    pub subtitle: String,
    pub amount: Option<String>,
    pub currency: String,
    /// `paid`, `pending` or `late`.
    pub status: &'static str,
    /// `amount` is an estimate: a service or a card's taxes not paid yet,
    /// in a projected month (see [`model::estimates`]).
    pub estimated: bool,
}

#[derive(Debug, Clone, Serialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct Commitments {
    pub items: Vec<Commitment>,
    pub paid: Vec<Money>,
    /// What is still to pay with an amount: card installments, loan
    /// installments (their share of the total) and, in a projected month,
    /// the estimates of services and card taxes.
    pub pending: Vec<Money>,
    /// Of `pending`, the installments: exact.
    pub pending_installments: Vec<Money>,
    /// Of `pending`, the estimates (only in a projected month).
    pub pending_estimated: Vec<Money>,
    /// What is still to pay without an amount (in a projected month,
    /// without an estimate either): «y 2 servicios».
    pub pending_note: Option<String>,
    pub paid_count: usize,
    pub pending_count: usize,
}

#[derive(Debug, Clone, Serialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct CategoryRow {
    pub category_id: Option<String>,
    pub name: String,
    pub currency: String,
    pub amount: String,
    /// Of the month's expenses in that currency.
    pub percent: f64,
    pub count: usize,
    pub budget: Option<BudgetRow>,
}

#[derive(Debug, Clone, Serialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct HistoryPoint {
    pub month: String,
    pub label: String,
    pub income: String,
    pub expenses: String,
    pub saved: String,
}

#[derive(Debug, Clone, Serialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct CardDebt {
    pub id: String,
    pub name: String,
    pub remaining: Vec<Money>,
    pub installments_left: u32,
    pub last_month: Option<String>,
}

#[derive(Debug, Clone, Serialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct MonthDue {
    pub month: String,
    pub label: String,
    pub amounts: Vec<Money>,
}

#[derive(Debug, Clone, Serialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct LoanProgress {
    pub id: String,
    pub name: String,
    pub currency: String,
    /// The total to pay, with interest.
    pub amount: String,
    pub paid_count: u32,
    pub count: u32,
    pub total_paid: String,
    pub percent: f64,
    /// What is still to pay: the unpaid installments, by what each should cost.
    pub remaining: String,
    pub installments_left: u32,
    /// The month of the last installment still to pay.
    pub last_month: Option<String>,
}

/// Cards, loans or both: what the month asks, what is owed and what comes
/// next. The month's installments of a projected month are the ones the
/// month before announced in `upcoming`.
#[derive(Debug, Clone, Serialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct DebtSummary {
    /// To pay in the month: its installments, paid or not, and up to the
    /// current month the late ones.
    pub month_total: Vec<Money>,
    /// Of `month_total`, what is paid.
    pub month_paid: Vec<Money>,
    /// Of `month_total`, what is still to pay.
    pub month_pending: Vec<Money>,
    /// What is owed: every unpaid installment, the month's included.
    pub remaining: Vec<Money>,
    /// The installments of the next three months.
    pub upcoming: Vec<MonthDue>,
    /// The month of the last installment still to pay: after it, nothing is owed.
    pub last_month: Option<String>,
}

/// What is owed, in a projected month from that month on (see
/// [`MonthNav::projected`]). Cards and loans go apart; `summary` adds both.
#[derive(Debug, Clone, Serialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct Debts {
    pub cards: Vec<CardDebt>,
    pub card_summary: DebtSummary,
    pub loans: Vec<LoanProgress>,
    pub loan_summary: DebtSummary,
    /// Cards and loans.
    pub summary: DebtSummary,
}

#[derive(Debug, Clone, Serialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct SavingsTotal {
    pub currency: String,
    pub balance: String,
    pub saved_this_month: String,
}

#[derive(Debug, Clone, Serialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct Overview {
    #[serde(flatten)]
    pub nav: MonthNav,
    pub balance: Vec<Balance>,
    pub pace: Option<Pace>,
    pub commitments: Commitments,
    /// The budgets in yellow or red this month, red first.
    pub budget_alerts: Vec<BudgetAlert>,
    pub categories: Vec<CategoryRow>,
    pub history: Vec<HistoryPoint>,
    pub debts: Debts,
    pub savings: Vec<SavingsTotal>,
    pub top_expenses: Vec<MovementRow>,
    pub recent: Vec<MovementRow>,
    /// Nothing loaded yet, ever.
    pub empty: bool,
}

pub fn finance_overview(app: crate::host::AppHandle, payload: MonthPayload) -> FinanceCommandResult<Overview> {
    check_month(&payload.month)?;
    read(&app, &payload.context, |connection| overview(connection, &payload.month))
}

fn percent(part: i128, whole: i128) -> Option<f64> {
    (whole > 0).then(|| ((part as f64 * 1000.0 / whole as f64).round()) / 10.0)
}

pub(crate) fn overview(connection: &Connection, month: &str) -> FinanceCommandResult<Overview> {
    let names = names(connection)?;
    let movements = month_movements(connection, month)?;
    let previous = month_movements(connection, &add_months(month, -1))?;
    let (from, to) = month_range(month).unwrap_or_default();
    let saved = model::saved_between(connection, &from, &to)?;
    let expenses = movements.iter().filter(|movement| movement.kind == "expense").collect::<Vec<_>>();

    // Balance, per currency.
    let mut currencies = movements.iter().map(|movement| movement.currency.clone()).collect::<Vec<_>>();
    currencies.extend(saved.keys().cloned());
    currencies.sort_by_key(|currency| (currency != "ARS", currency.clone()));
    currencies.dedup();
    let balance = currencies
        .iter()
        .map(|currency| {
            let of = |movement: &&Movement| &movement.currency == currency;
            let salary: i128 = movements.iter().filter(of).filter(|m| m.kind == "income" && m.category_id.as_deref() == Some(CATEGORY_SALARY.0)).map(|m| cents(&m.amount)).sum();
            let income: i128 = movements.iter().filter(of).filter(|m| m.kind == "income").map(|m| cents(&m.amount)).sum();
            let spent: i128 = movements.iter().filter(of).filter(|m| m.kind == "expense").map(|m| cents(&m.amount)).sum();
            let before: i128 = previous.iter().filter(of).filter(|m| m.kind == "expense").map(|m| cents(&m.amount)).sum();
            let saved_here = saved.get(currency).copied().unwrap_or(0);
            Balance {
                currency: currency.clone(),
                income: format_cents(income),
                salary: format_cents(salary),
                other_income: format_cents(income - salary),
                expenses: format_cents(spent),
                saved: format_cents(saved_here),
                left: format_cents(income - spent - saved_here),
                spent_percent: percent(spent, income),
                saved_percent: percent(saved_here.max(0), income),
                previous_expenses: format_cents(before),
                expenses_change: (before > 0).then(|| (((spent - before) as f64 * 1000.0 / before as f64).round()) / 10.0),
            }
        })
        .collect::<Vec<_>>();

    // Pace, in pesos.
    let pesos = expenses.iter().filter(|movement| movement.currency == "ARS").copied().collect::<Vec<_>>();
    let pace = (!pesos.is_empty()).then(|| {
        let total: i128 = pesos.iter().map(|movement| cents(&movement.amount)).sum();
        let days = days_in_month(month);
        let current = month == current_month();
        let elapsed = if current { today().get(8..10).and_then(|day| day.parse::<u32>().ok()).unwrap_or(days).max(1) } else { days };
        Pace {
            days_elapsed: elapsed,
            days_in_month: days,
            daily_average: format_cents(total / i128::from(elapsed)),
            projected: current.then(|| format_cents(total * i128::from(days) / i128::from(elapsed))),
            expense_count: pesos.len(),
            biggest: pesos.iter().max_by_key(|movement| cents(&movement.amount)).map(|movement| row(movement, &names)),
        }
    });

    // Categories, with their budgets.
    let budget_rows = budgets::budgets_of_month(connection, month)?;
    let budget_alerts = budgets::alerts_of(&budget_rows, month);
    let mut by_category: BTreeMap<(String, Option<String>), (i128, usize)> = BTreeMap::new();
    for movement in &expenses {
        let entry = by_category.entry((movement.currency.clone(), movement.category_id.clone())).or_default();
        entry.0 += cents(&movement.amount);
        entry.1 += 1;
    }
    let spent_by_currency = totals_of(expenses.iter().copied());
    let mut categories = by_category
        .into_iter()
        .map(|((currency, category_id), (amount, count))| CategoryRow {
            name: category_id.as_ref().and_then(|id| names.categories.get(id)).cloned().unwrap_or_else(|| "Sin categoría".into()),
            budget: budget_rows.iter().find(|budget| Some(&budget.category_id) == category_id.as_ref() && budget.currency == currency).cloned(),
            percent: percent(amount, spent_by_currency.get(&currency).copied().unwrap_or(0)).unwrap_or(0.0),
            amount: format_cents(amount),
            category_id,
            currency,
            count,
        })
        .collect::<Vec<_>>();
    // Budgets of categories with nothing spent yet also show.
    for budget in &budget_rows {
        if !categories.iter().any(|row| row.category_id.as_deref() == Some(budget.category_id.as_str()) && row.currency == budget.currency) {
            categories.push(CategoryRow {
                category_id: Some(budget.category_id.clone()),
                name: budget.category_name.clone(),
                currency: budget.currency.clone(),
                amount: "0.00".into(),
                percent: 0.0,
                count: 0,
                budget: Some(budget.clone()),
            });
        }
    }
    categories.sort_by(|a, b| (a.currency != "ARS", -cents(&a.amount), &a.name).cmp(&(b.currency != "ARS", -cents(&b.amount), &b.name)));

    // Six months, in pesos.
    let mut history = Vec::new();
    for offset in (0..6).rev() {
        let point = add_months(month, -offset);
        let rows = month_movements(connection, &point)?;
        let (start, end) = month_range(&point).unwrap_or_default();
        let saved = model::saved_between(connection, &start, &end)?;
        let sum = |kind: &str| rows.iter().filter(|m| m.kind == kind && m.currency == "ARS").map(|m| cents(&m.amount)).sum::<i128>();
        history.push(HistoryPoint {
            label: month_short(&point),
            month: point,
            income: format_cents(sum("income")),
            expenses: format_cents(sum("expense")),
            saved: format_cents(saved.get("ARS").copied().unwrap_or(0)),
        });
    }

    let purchases = model::purchases_in(model::purchase_states(connection)?, month);
    let loans = model::loans_in(model::loan_states(connection)?, month);
    let commitments = commitments(connection, month, &purchases, &loans)?;
    let debts = debts(connection, month, &purchases, &loans)?;

    // Savings.
    let balances = model::reserve_balances(connection)?;
    let mut savings_by_currency: BTreeMap<String, i128> = BTreeMap::new();
    for reserve in model::list_reserves(connection)? {
        *savings_by_currency.entry(reserve.currency.clone()).or_default() += balances.get(&reserve.id).copied().unwrap_or(0);
    }
    let mut savings = Vec::new();
    for (currency, balance) in &savings_by_currency {
        let month = saved_in_reserves(connection, &from, &to, currency)?;
        savings.push(SavingsTotal { currency: currency.clone(), balance: format_cents(*balance), saved_this_month: format_cents(month) });
    }
    savings.sort_by_key(|total| total.currency != "ARS");

    let mut top = expenses.clone();
    top.sort_by_key(|movement| -cents(&movement.amount));
    let empty: bool = connection.query_row(
        "SELECT NOT EXISTS(SELECT 1 FROM finance_movements) AND NOT EXISTS(SELECT 1 FROM finance_card_purchases) AND NOT EXISTS(SELECT 1 FROM finance_services) AND NOT EXISTS(SELECT 1 FROM finance_loans)",
        [],
        |row| row.get(0),
    )?;
    Ok(Overview {
        nav: nav(month),
        balance,
        pace,
        commitments,
        budget_alerts,
        categories,
        history,
        debts,
        savings,
        top_expenses: top.iter().take(5).map(|movement| row(movement, &names)).collect(),
        recent: movements.iter().take(8).map(|movement| row(movement, &names)).collect(),
        empty,
    })
}

/// What reserves of `currency` grew in the dates, net.
fn saved_in_reserves(connection: &Connection, from: &str, to: &str, currency: &str) -> FinanceCommandResult<i128> {
    let reserves = model::list_reserves(connection)?.into_iter().filter(|reserve| reserve.currency == currency).map(|reserve| reserve.id).collect::<Vec<_>>();
    Ok(model::list_savings_movements(connection)?
        .into_iter()
        .filter(|movement| reserves.contains(&movement.reserve_id) && movement.date.as_str() >= from && movement.date.as_str() <= to)
        .map(|movement| if movement.kind == "deposit" { cents(&movement.amount) } else { -cents(&movement.amount) })
        .sum())
}

fn commitments(connection: &Connection, month: &str, purchases: &[PurchaseState], loans: &[model::LoanState]) -> FinanceCommandResult<Commitments> {
    let mut items = Vec::new();
    let taxes = model::card_taxes_payments(connection)?;
    let estimates = month_estimates(connection, month)?;
    for service in model::services_of_month(connection, month)? {
        // A service costs what its payment says. Before paying it, nothing;
        // in a projected month, what its last payment did cost.
        let estimate = estimates.as_ref().and_then(|estimates| estimates.services.get(&service.service.id)).filter(|_| service.paid.is_none());
        let (amount, currency, status, subtitle) = match (&service.paid, estimate) {
            (Some(paid), _) => (Some(paid.amount.clone()), service.currency.clone().unwrap_or_else(|| "ARS".into()), "paid", format!("Pagado el {}", day_label(&paid.date))),
            (None, Some(estimate)) => (Some(estimate.amount.clone()), estimate.currency.clone(), "pending", estimated_subtitle(estimate)),
            (None, None) => (None, "ARS".to_string(), "pending", "Sin pagar".to_string()),
        };
        items.push(Commitment {
            kind: "service",
            id: service.service.id.clone(),
            title: service.service.name.clone(),
            subtitle,
            amount,
            currency,
            status,
            estimated: estimate.is_some(),
        });
    }
    for card in model::list_cards(connection)? {
        let due = model::card_installments(purchases, &card.id, month);
        let mut by_currency: BTreeMap<String, (i128, i128, usize, bool)> = BTreeMap::new();
        for installment in &due {
            let entry = by_currency.entry(installment.currency.clone()).or_default();
            if installment.paid.is_some() {
                entry.0 += cents(&installment.amount);
            } else {
                entry.1 += cents(&installment.amount);
                entry.3 |= installment.late;
            }
            entry.2 += 1;
        }
        for (currency, (paid, pending, count, late)) in by_currency {
            let status = if pending == 0 { "paid" } else if late { "late" } else { "pending" };
            let subtitle = format!("{count} {}", if count == 1 { "cuota" } else { "cuotas" });
            items.push(Commitment {
                kind: "card",
                id: card.id.clone(),
                title: card.name.clone(),
                subtitle,
                amount: Some(format_cents(if pending == 0 { paid } else { pending })),
                currency,
                status,
                estimated: false,
            });
        }
        // The summary's taxes cost what their payment says. Before paying
        // them, nothing; in a projected month, what the last ones did cost.
        if let Some(card_taxes) = model::card_taxes_of(purchases, &taxes, &card.id, month) {
            let estimate = estimates.as_ref().and_then(|estimates| estimates.card_taxes.get(&card.id)).filter(|_| card_taxes.paid.is_none());
            let (amount, currency, status, subtitle) = match (&card_taxes.paid, estimate) {
                (Some(paid), _) => (Some(paid.amount.clone()), card_taxes.currency.clone(), "paid", format!("Pagados el {}", day_label(&paid.date))),
                (None, Some(estimate)) => (Some(estimate.amount.clone()), estimate.currency.clone(), "pending", estimated_subtitle(estimate)),
                (None, None) => (None, card_taxes.currency.clone(), "pending", "Sin pagar".to_string()),
            };
            items.push(Commitment {
                kind: "card-taxes",
                id: card.id.clone(),
                title: format!("Impuestos de {}", card.name),
                subtitle,
                amount,
                currency,
                status,
                estimated: estimate.is_some(),
            });
        }
    }
    for state in loans {
        let installment = state.installment_of(month);
        let late = state.unpaid_before(month);
        if installment.is_none() && late.is_empty() {
            continue;
        }
        // Installments are about the same each month: before paying one, its
        // share of the total; once paid, what it did cost. The late ones add
        // what they should cost.
        let late_amount: i128 = late.iter().map(|installment| cents(&installment.amount)).sum();
        let (amount, status) = match installment {
            Some(LoanInstallment { paid: Some(paid), .. }) if late.is_empty() => (paid.amount.clone(), "paid"),
            _ => {
                let due = installment.filter(|installment| installment.paid.is_none()).map_or(0, |installment| cents(&installment.amount));
                (format_cents(due + late_amount), if late.is_empty() { "pending" } else { "late" })
            }
        };
        items.push(Commitment {
            kind: "loan",
            id: state.loan.id.clone(),
            title: state.loan.name.clone(),
            subtitle: loan_subtitle(installment, late.len(), state.loan.installment_count),
            amount: Some(amount),
            currency: state.loan.currency.clone(),
            status,
            estimated: false,
        });
    }
    let mut paid = BTreeMap::new();
    let mut installments = BTreeMap::new();
    let mut estimated = BTreeMap::new();
    for item in &items {
        let target = if item.status == "paid" {
            &mut paid
        } else if item.estimated {
            &mut estimated
        } else {
            &mut installments
        };
        *target.entry(item.currency.clone()).or_insert(0) += item.amount.as_deref().map(cents).unwrap_or(0);
    }
    items.sort_by_key(|item| (item.status == "paid", item.status != "late"));
    let unknown = |kind: &str| items.iter().filter(|item| item.kind == kind && item.status != "paid" && item.amount.is_none()).count();
    Ok(Commitments {
        paid_count: items.iter().filter(|item| item.status == "paid").count(),
        pending_count: items.iter().filter(|item| item.status != "paid").count(),
        pending_note: missing_note(unknown("service"), unknown("card-taxes"), estimates.is_some()),
        paid: money_list(&paid),
        pending: money_list(&sum_maps(&installments, &estimated)),
        pending_installments: money_list(&installments),
        pending_estimated: money_list(&estimated),
        items,
    })
}

/// The estimates of a projected month: another month has none, and what is
/// not paid has no amount.
fn month_estimates(connection: &Connection, month: &str) -> FinanceCommandResult<Option<model::Estimates>> {
    Ok(if model::is_projected(month) { Some(model::estimates(connection, &current_month())?) } else { None })
}

/// «Estimado con el pago de diciembre 2026».
fn estimated_subtitle(estimate: &model::Estimate) -> String {
    format!("Estimado con el pago de {}", month_label(&estimate.month))
}

/// «Cuota 5 de 12 · 1 atrasada», or only the late ones once the loan's
/// months are over.
fn loan_subtitle(installment: Option<&LoanInstallment>, late: usize, count: u32) -> String {
    let late_text = match late {
        0 => None,
        1 => Some("1 atrasada".to_string()),
        late => Some(format!("{late} atrasadas")),
    };
    match (installment, late_text) {
        (Some(installment), None) => format!("Cuota {} de {count}", installment.number),
        (Some(installment), Some(late)) => format!("Cuota {} de {count} · {late}", installment.number),
        (None, Some(_)) if late == 1 => "1 cuota atrasada".to_string(),
        (None, _) => format!("{late} cuotas atrasadas"),
    }
}

/// What is still to pay without an amount: «2 servicios», «los impuestos
/// de 1 tarjeta». Loan installments have theirs (see `LoanInstallment`).
pub(crate) fn unknown_note(services: usize, card_taxes: usize) -> Option<String> {
    let parts = [
        (services > 0).then(|| if services == 1 { "1 servicio".to_string() } else { format!("{services} servicios") }),
        (card_taxes > 0).then(|| if card_taxes == 1 { "los impuestos de 1 tarjeta".to_string() } else { format!("los impuestos de {card_taxes} tarjetas") }),
    ];
    let parts = parts.into_iter().flatten().collect::<Vec<_>>();
    match parts.split_last() {
        None => None,
        Some((last, [])) => Some(last.clone()),
        Some((last, rest)) => Some(format!("{} y {last}", rest.join(", "))),
    }
}

/// What has no amount: in a projected month, not even an estimate (it was
/// never paid): «1 servicio sin estimar».
fn missing_note(services: usize, card_taxes: usize, projected: bool) -> Option<String> {
    unknown_note(services, card_taxes).map(|note| if projected { format!("{note} sin estimar") } else { note })
}

/// One installment, for the sums of what is owed.
struct Due<'a> {
    currency: &'a str,
    month: &'a str,
    amount: i128,
    paid: Option<i128>,
    /// The date of the payment: empty when not paid, or paid on paper.
    paid_on: &'a str,
}

impl<'a> Due<'a> {
    fn of(currency: &'a str, month: &'a str, amount: &str, paid: Option<&'a model::Payment>) -> Self {
        Due { currency, month, amount: cents(amount), paid: paid.map(|paid| cents(&paid.amount)), paid_on: paid.map_or("", |paid| paid.date.as_str()) }
    }
}

/// The sums of a group of debts (cards or loans) as it is added up.
#[derive(Default)]
struct DebtTally {
    month_paid: BTreeMap<String, i128>,
    month_pending: BTreeMap<String, i128>,
    remaining: BTreeMap<String, i128>,
    upcoming: [BTreeMap<String, i128>; 3],
    last: Option<String>,
}

impl DebtTally {
    /// Adds an installment: `shown` is the month shown, `months` the next
    /// three. An unpaid installment before `shown` is late: it is to pay in
    /// `shown` (a projected month has none, they are paid on paper), and
    /// once paid in `shown`, it is paid in it.
    fn add(&mut self, due: Due<'_>, shown: &str, months: &[String; 3]) {
        let currency = due.currency.to_string();
        if let Some(paid) = due.paid {
            if due.month == shown || (due.month < shown && due.paid_on.starts_with(shown)) {
                *self.month_paid.entry(currency).or_default() += paid;
            }
            return;
        }
        if due.month <= shown {
            *self.month_pending.entry(currency.clone()).or_default() += due.amount;
        }
        if let Some(index) = months.iter().position(|month| month == due.month) {
            *self.upcoming[index].entry(currency.clone()).or_default() += due.amount;
        }
        *self.remaining.entry(currency).or_default() += due.amount;
        if self.last.as_deref().is_none_or(|last| due.month > last) {
            self.last = Some(due.month.to_string());
        }
    }

    fn merge(&self, other: &DebtTally) -> DebtTally {
        DebtTally {
            month_paid: sum_maps(&self.month_paid, &other.month_paid),
            month_pending: sum_maps(&self.month_pending, &other.month_pending),
            remaining: sum_maps(&self.remaining, &other.remaining),
            upcoming: std::array::from_fn(|index| sum_maps(&self.upcoming[index], &other.upcoming[index])),
            last: self.last.clone().max(other.last.clone()),
        }
    }

    fn summary(&self, months: &[String; 3]) -> DebtSummary {
        DebtSummary {
            month_total: money_list(&sum_maps(&self.month_paid, &self.month_pending)),
            month_paid: money_list(&self.month_paid),
            month_pending: money_list(&self.month_pending),
            remaining: money_list(&self.remaining),
            upcoming: months.iter().zip(&self.upcoming).map(|(month, amounts)| MonthDue { label: month_label(month), month: month.clone(), amounts: money_list(amounts) }).collect(),
            last_month: self.last.as_deref().map(month_label),
        }
    }
}

/// Every installment counts, also of what is finished: its last one may be
/// paid in the month shown. Only what still owes is listed.
fn debts(connection: &Connection, month: &str, purchases: &[PurchaseState], loans: &[model::LoanState]) -> FinanceCommandResult<Debts> {
    let months: [String; 3] = std::array::from_fn(|index| add_months(month, index as i32 + 1));
    let mut all_cards = DebtTally::default();
    let mut cards = Vec::new();
    for card in model::list_cards(connection)? {
        let mut tally = DebtTally::default();
        let mut left = 0;
        for state in purchases.iter().filter(|state| state.purchase.card_id == card.id) {
            if !state.finished {
                left += state.purchase.installment_count - state.paid_count;
            }
            for installment in &state.installments {
                for group in [&mut tally, &mut all_cards] {
                    group.add(Due::of(&state.purchase.currency, &installment.month, &installment.amount, installment.paid.as_ref()), month, &months);
                }
            }
        }
        if left > 0 {
            cards.push(CardDebt { id: card.id, name: card.name, remaining: money_list(&tally.remaining), installments_left: left, last_month: tally.last.as_deref().map(month_label) });
        }
    }
    let mut all_loans = DebtTally::default();
    let mut progress = Vec::new();
    for state in loans {
        let mut tally = DebtTally::default();
        for installment in &state.installments {
            for group in [&mut tally, &mut all_loans] {
                group.add(Due::of(&state.loan.currency, &installment.month, &installment.amount, installment.paid.as_ref()), month, &months);
            }
        }
        if state.finished {
            continue;
        }
        progress.push(LoanProgress {
            id: state.loan.id.clone(),
            name: state.loan.name.clone(),
            currency: state.loan.currency.clone(),
            amount: state.loan.amount.clone(),
            paid_count: state.paid_count,
            count: state.loan.installment_count,
            total_paid: state.total_paid.clone(),
            percent: percent(i128::from(state.paid_count), i128::from(state.loan.installment_count)).unwrap_or(0.0),
            remaining: format_cents(state.remaining()),
            installments_left: state.installments.iter().filter(|installment| installment.paid.is_none()).count() as u32,
            last_month: tally.last.as_deref().map(month_label),
        });
    }
    Ok(Debts {
        cards,
        card_summary: all_cards.summary(&months),
        loans: progress,
        loan_summary: all_loans.summary(&months),
        summary: all_cards.merge(&all_loans).summary(&months),
    })
}

// ---------------------------------------------------------------------------
// Payments of the month
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Serialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct ServicePayment {
    pub id: String,
    pub name: String,
    /// The month's payment: its amount is the only one shown.
    pub paid: Option<model::Payment>,
    pub currency: Option<String>,
    /// Not paid in a projected month: what its last payment did cost.
    pub estimate: Option<model::Estimate>,
}

#[derive(Debug, Clone, Serialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct InstallmentRow {
    pub purchase_id: String,
    pub name: String,
    pub number: u32,
    pub count: u32,
    pub month: String,
    pub amount: String,
    pub currency: String,
    pub paid: Option<model::Payment>,
    pub late: bool,
}

#[derive(Debug, Clone, Serialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct PurchaseRow {
    pub id: String,
    pub name: String,
    pub category: Option<String>,
    pub total: String,
    pub currency: String,
    pub count: u32,
    pub paid_count: u32,
    pub remaining: String,
    pub first_month: String,
    pub last_month: String,
    pub finished: bool,
}

#[derive(Debug, Clone, Serialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct CardMonth {
    pub id: String,
    pub name: String,
    /// The installments of the month (and earlier ones unpaid).
    pub installments: Vec<InstallmentRow>,
    pub total: Vec<Money>,
    pub pending: Vec<Money>,
    pub pending_count: usize,
    /// Everything the card still owes.
    pub debt: Vec<Money>,
    pub purchases: Vec<PurchaseRow>,
    /// The taxes of the month's summary: only when it has installments.
    pub taxes: Option<model::CardTaxes>,
    /// Those taxes not paid in a projected month: what the last ones did cost.
    pub taxes_estimate: Option<model::Estimate>,
}

#[derive(Debug, Clone, Serialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct LoanMonth {
    pub id: String,
    pub name: String,
    pub currency: String,
    /// The total to pay, with interest.
    pub amount: String,
    pub count: u32,
    /// The installment that falls in the month.
    pub number: Option<u32>,
    /// What that installment should cost (its share of the total).
    pub installment_amount: Option<String>,
    pub paid: Option<model::Payment>,
    pub next_number: Option<u32>,
    pub paid_count: u32,
    pub total_paid: String,
    pub late_count: usize,
    /// What the late installments should cost, when there are.
    pub late_amount: Option<String>,
    pub finished: bool,
}

#[derive(Debug, Clone, Serialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct Payments {
    #[serde(flatten)]
    pub nav: MonthNav,
    pub services: Vec<ServicePayment>,
    pub cards: Vec<CardMonth>,
    pub loans: Vec<LoanMonth>,
    pub paid: Vec<Money>,
    /// What is still to pay with an amount: card installments and loan
    /// installments (their share of the total), the late ones included,
    /// and in a projected month the estimates of services and card taxes.
    pub pending: Vec<Money>,
    /// Of `pending`, the installments: exact.
    pub pending_installments: Vec<Money>,
    /// Of `pending`, the estimates (only in a projected month).
    pub pending_estimated: Vec<Money>,
    /// What is still to pay without an amount (in a projected month,
    /// without an estimate either).
    pub pending_note: Option<String>,
}

pub fn finance_payments(app: crate::host::AppHandle, payload: MonthPayload) -> FinanceCommandResult<Payments> {
    check_month(&payload.month)?;
    read(&app, &payload.context, |connection| payments(connection, &payload.month))
}

pub(crate) fn payments(connection: &Connection, month: &str) -> FinanceCommandResult<Payments> {
    let categories = model::list_categories(connection)?.into_iter().map(|category: Category| (category.id, category.name)).collect::<HashMap<_, _>>();
    let purchases = model::purchases_in(model::purchase_states(connection)?, month);
    let loans = model::loans_in(model::loan_states(connection)?, month);
    let taxes = model::card_taxes_payments(connection)?;
    let estimates = month_estimates(connection, month)?;
    let mut paid = BTreeMap::new();
    let mut pending = BTreeMap::new();
    let mut estimated = BTreeMap::new();
    let services = model::services_of_month(connection, month)?
        .into_iter()
        .map(|service| {
            if let (Some(payment), Some(currency)) = (&service.paid, &service.currency) {
                *paid.entry(currency.clone()).or_insert(0) += cents(&payment.amount);
            }
            let estimate = estimates.as_ref().and_then(|estimates| estimates.services.get(&service.service.id)).filter(|_| service.paid.is_none()).cloned();
            if let Some(estimate) = &estimate {
                *estimated.entry(estimate.currency.clone()).or_insert(0) += cents(&estimate.amount);
            }
            ServicePayment { id: service.service.id, name: service.service.name, paid: service.paid, currency: service.currency, estimate }
        })
        .collect::<Vec<_>>();
    let cards = model::list_cards(connection)?
        .into_iter()
        .map(|card| {
            let installments = model::card_installments(&purchases, &card.id, month)
                .into_iter()
                .map(|installment| InstallmentRow {
                    purchase_id: installment.purchase_id,
                    name: installment.name,
                    number: installment.number,
                    count: installment.count,
                    month: installment.month,
                    amount: installment.amount,
                    currency: installment.currency,
                    paid: installment.paid,
                    late: installment.late,
                })
                .collect::<Vec<_>>();
            let mut total = BTreeMap::new();
            let mut card_pending = BTreeMap::new();
            for installment in &installments {
                *total.entry(installment.currency.clone()).or_insert(0) += cents(&installment.amount);
                let target = if installment.paid.is_some() { &mut paid } else { &mut pending };
                *target.entry(installment.currency.clone()).or_insert(0) += cents(&installment.amount);
                if installment.paid.is_none() {
                    *card_pending.entry(installment.currency.clone()).or_insert(0) += cents(&installment.amount);
                }
            }
            let card_taxes = model::card_taxes_of(&purchases, &taxes, &card.id, month);
            if let Some(payment) = card_taxes.as_ref().and_then(|card_taxes| card_taxes.paid.as_ref().map(|paid| (paid, &card_taxes.currency))) {
                *total.entry(payment.1.clone()).or_insert(0) += cents(&payment.0.amount);
                *paid.entry(payment.1.clone()).or_insert(0) += cents(&payment.0.amount);
            }
            let taxes_estimate = card_taxes
                .as_ref()
                .filter(|card_taxes| card_taxes.paid.is_none())
                .and_then(|_| estimates.as_ref().and_then(|estimates| estimates.card_taxes.get(&card.id)))
                .cloned();
            if let Some(estimate) = &taxes_estimate {
                *estimated.entry(estimate.currency.clone()).or_insert(0) += cents(&estimate.amount);
            }
            let mut debt = BTreeMap::new();
            let mut rows = Vec::new();
            for state in purchases.iter().filter(|state| state.purchase.card_id == card.id) {
                if !state.finished {
                    *debt.entry(state.purchase.currency.clone()).or_insert(0) += cents(&state.remaining);
                }
                // Finished purchases show for a while after their last month.
                if !state.finished || crate::finance::months_between(&state.last_month(), month) <= 1 {
                    rows.push(PurchaseRow {
                        id: state.purchase.id.clone(),
                        name: state.purchase.name.clone(),
                        category: state.purchase.category_id.as_ref().and_then(|id| categories.get(id)).cloned(),
                        total: state.purchase.total.clone(),
                        currency: state.purchase.currency.clone(),
                        count: state.purchase.installment_count,
                        paid_count: state.paid_count,
                        remaining: state.remaining.clone(),
                        first_month: state.purchase.first_month.clone(),
                        last_month: state.last_month(),
                        finished: state.finished,
                    });
                }
            }
            rows.sort_by_key(|row| (row.finished, std::cmp::Reverse(row.first_month.clone())));
            CardMonth {
                pending_count: installments.iter().filter(|installment| installment.paid.is_none()).count(),
                id: card.id,
                name: card.name,
                installments,
                total: money_list(&total),
                pending: money_list(&card_pending),
                debt: money_list(&debt),
                purchases: rows,
                taxes: card_taxes,
                taxes_estimate,
            }
        })
        .collect::<Vec<_>>();
    let loans: Vec<LoanMonth> = loans
        .iter()
        .filter(|state| !state.finished || state.installments.iter().any(|installment| installment.paid.as_ref().is_some_and(|paid| paid.date.starts_with(month))))
        .map(|state| {
            let installment = state.installment_of(month);
            match installment.map(|installment| (installment, installment.paid.as_ref())) {
                Some((_, Some(payment))) => *paid.entry(state.loan.currency.clone()).or_insert(0) += cents(&payment.amount),
                Some((installment, None)) => *pending.entry(state.loan.currency.clone()).or_insert(0) += cents(&installment.amount),
                None => {}
            }
            // The late installments are still to pay in the month.
            let late = state.unpaid_before(month);
            let late_amount: i128 = late.iter().map(|installment| cents(&installment.amount)).sum();
            if late_amount > 0 {
                *pending.entry(state.loan.currency.clone()).or_insert(0) += late_amount;
            }
            LoanMonth {
                id: state.loan.id.clone(),
                name: state.loan.name.clone(),
                currency: state.loan.currency.clone(),
                amount: state.loan.amount.clone(),
                count: state.loan.installment_count,
                number: installment.map(|installment| installment.number),
                installment_amount: installment.map(|installment| installment.amount.clone()),
                paid: installment.and_then(|installment| installment.paid.clone()),
                next_number: state.next_number,
                paid_count: state.paid_count,
                total_paid: state.total_paid.clone(),
                late_count: late.len(),
                late_amount: (!late.is_empty()).then(|| format_cents(late_amount)),
                finished: state.finished,
            }
        })
        .collect();
    let services_left = services.iter().filter(|service| service.paid.is_none() && service.estimate.is_none()).count();
    let taxes_left = cards.iter().filter(|card| card.taxes.as_ref().is_some_and(|taxes| taxes.paid.is_none()) && card.taxes_estimate.is_none()).count();
    Ok(Payments {
        nav: nav(month),
        pending_note: missing_note(services_left, taxes_left, estimates.is_some()),
        services,
        cards,
        loans,
        paid: money_list(&paid),
        pending: money_list(&sum_maps(&pending, &estimated)),
        pending_installments: money_list(&pending),
        pending_estimated: money_list(&estimated),
    })
}

// ---------------------------------------------------------------------------
// Movements and history
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MovementFilter {
    /// `expense`, `income` or empty for both.
    #[serde(default)]
    pub kind: String,
    #[serde(default)]
    pub category_id: String,
    #[serde(default)]
    pub search: String,
}

impl MovementFilter {
    fn keeps(&self, movement: &MovementRow) -> bool {
        let folded = crate::finance_ops::fold(&self.search);
        (self.kind.is_empty() || movement.kind == self.kind)
            && (self.category_id.is_empty() || movement.category_id.as_deref() == Some(self.category_id.as_str()) || (self.category_id == "none" && movement.category_id.is_none()))
            && (folded.is_empty()
                || [Some(&movement.name), movement.category.as_ref(), movement.detail.as_ref()]
                    .into_iter()
                    .flatten()
                    .any(|text| crate::finance_ops::fold(text).contains(&folded))
                || crate::finance::typed_cents(&serde_json::Value::String(self.search.clone())).is_some_and(|wanted| wanted == cents(&movement.amount)))
    }
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MovementsPayload {
    pub context: FinanceContext,
    pub month: String,
    #[serde(default)]
    pub filter: MovementFilter,
}

#[derive(Debug, Clone, Serialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct FilterOption {
    pub id: String,
    pub name: String,
}

#[derive(Debug, Clone, Serialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct MovementsView {
    #[serde(flatten)]
    pub nav: MonthNav,
    pub rows: Vec<MovementRow>,
    pub income: Vec<Money>,
    pub expenses: Vec<Money>,
    pub categories: Vec<FilterOption>,
}

pub fn finance_movements(app: crate::host::AppHandle, payload: MovementsPayload) -> FinanceCommandResult<MovementsView> {
    check_month(&payload.month)?;
    read(&app, &payload.context, |connection| movements_view(connection, &payload.month, &payload.filter))
}

pub(crate) fn movements_view(connection: &Connection, month: &str, filter: &MovementFilter) -> FinanceCommandResult<MovementsView> {
    let names = names(connection)?;
    let rows = month_movements(connection, month)?.iter().map(|movement| row(movement, &names)).filter(|row| filter.keeps(row)).collect::<Vec<_>>();
    let sum = |kind: &str| {
        let mut totals = BTreeMap::new();
        for row in rows.iter().filter(|row| row.kind == kind) {
            *totals.entry(row.currency.clone()).or_insert(0) += cents(&row.amount);
        }
        money_list(&totals)
    };
    Ok(MovementsView {
        nav: nav(month),
        income: sum("income"),
        expenses: sum("expense"),
        categories: model::list_categories(connection)?.into_iter().map(|category| FilterOption { id: category.id, name: category.name }).collect(),
        rows,
    })
}

/// Every movement between two dates, oldest first, as rows (for exports).
pub(crate) fn rows_between(connection: &Connection, from: &str, to: &str) -> FinanceCommandResult<Vec<MovementRow>> {
    let names = names(connection)?;
    let mut rows = model::movements_between(connection, from, to)?.iter().map(|movement| row(movement, &names)).collect::<Vec<_>>();
    rows.reverse();
    Ok(rows)
}

const SEARCH_PAGE: usize = 200;

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SearchPayload {
    pub context: FinanceContext,
    #[serde(default)]
    pub filter: MovementFilter,
    #[serde(default)]
    pub page: usize,
}

#[derive(Debug, Clone, Serialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct SearchMonth {
    pub month: String,
    pub label: String,
    pub rows: Vec<MovementRow>,
}

#[derive(Debug, Clone, Serialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct SearchResult {
    pub count: usize,
    pub page: usize,
    pub has_more: bool,
    pub months: Vec<SearchMonth>,
    pub income: Vec<Money>,
    pub expenses: Vec<Money>,
}

pub fn finance_search(app: crate::host::AppHandle, payload: SearchPayload) -> FinanceCommandResult<SearchResult> {
    read(&app, &payload.context, |connection| search(connection, &payload.filter, payload.page))
}

pub(crate) fn search(connection: &Connection, filter: &MovementFilter, page: usize) -> FinanceCommandResult<SearchResult> {
    let names = names(connection)?;
    let all = model::movements_between(connection, "0000-01-01", "9999-12-31")?
        .iter()
        .map(|movement| row(movement, &names))
        .filter(|row| filter.keeps(row))
        .collect::<Vec<_>>();
    let mut income = BTreeMap::new();
    let mut expenses = BTreeMap::new();
    for row in &all {
        let target = if row.kind == "income" { &mut income } else { &mut expenses };
        *target.entry(row.currency.clone()).or_insert(0) += cents(&row.amount);
    }
    let start = page * SEARCH_PAGE;
    let mut months: Vec<SearchMonth> = Vec::new();
    for row in all.iter().skip(start).take(SEARCH_PAGE) {
        let month = row.date.get(0..7).unwrap_or_default().to_string();
        match months.last_mut() {
            Some(last) if last.month == month => last.rows.push(row.clone()),
            _ => months.push(SearchMonth { label: month_label(&month), month, rows: vec![row.clone()] }),
        }
    }
    Ok(SearchResult { count: all.len(), page, has_more: all.len() > start + SEARCH_PAGE, months, income: money_list(&income), expenses: money_list(&expenses) })
}

// ---------------------------------------------------------------------------
// Savings
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Serialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct ReserveRow {
    pub id: String,
    pub name: String,
    pub currency: String,
    pub balance: String,
    pub goal: Option<String>,
    pub goal_percent: Option<f64>,
    pub saved_this_month: String,
}

#[derive(Debug, Clone, Serialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct SavingsRow {
    pub id: String,
    /// `savings` or `exchange`: the form that edits it.
    pub kind: &'static str,
    pub title: String,
    pub reserve: String,
    /// `deposit` or `withdrawal`.
    pub direction: String,
    pub amount: String,
    pub currency: String,
    pub pesos: Option<String>,
    pub date: String,
    pub note: String,
}

#[derive(Debug, Clone, Serialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct DollarValue {
    pub quote: String,
    pub rate: f64,
    pub pesos: String,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SavingsView {
    pub reserves: Vec<ReserveRow>,
    pub totals: Vec<SavingsTotal>,
    /// The dollars saved, in pesos at the blue (or official) buying rate.
    pub dollars_in_pesos: Option<DollarValue>,
    pub movements: Vec<SavingsRow>,
    pub quotes: Vec<crate::services::finance_external::DollarQuote>,
    pub quotes_error: Option<String>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SavingsPayload {
    pub context: FinanceContext,
}

pub async fn finance_savings(app: crate::host::AppHandle, payload: SavingsPayload) -> FinanceCommandResult<SavingsView> {
    let mut view = read(&app, &payload.context, savings)?;
    match crate::services::finance_external::dollar_quotes().await {
        Ok(quotes) => {
            let dollars = view.totals.iter().find(|total| total.currency == "USD").map(|total| cents(&total.balance)).unwrap_or(0);
            let quote = ["blue", "oficial"].iter().find_map(|kind| quotes.iter().find(|quote| quote.kind == *kind));
            if let (Some(quote), true) = (quote, dollars > 0) {
                let pesos = (dollars as f64 * quote.buy).round() as i128;
                view.dollars_in_pesos = Some(DollarValue { quote: quote.name.clone(), rate: quote.buy, pesos: format_cents(pesos) });
            }
            view.quotes = quotes;
        }
        Err(error) => view.quotes_error = Some(error),
    }
    Ok(view)
}

pub(crate) fn savings(connection: &Connection) -> FinanceCommandResult<SavingsView> {
    let reserves = model::list_reserves(connection)?;
    let balances = model::reserve_balances(connection)?;
    let (from, to) = month_range(&current_month()).unwrap_or_default();
    let movements = model::list_savings_movements(connection)?;
    let rows = reserves
        .iter()
        .map(|reserve| {
            let balance = balances.get(&reserve.id).copied().unwrap_or(0);
            let month: i128 = movements
                .iter()
                .filter(|movement| movement.reserve_id == reserve.id && movement.date.as_str() >= from.as_str() && movement.date.as_str() <= to.as_str())
                .map(|movement| if movement.kind == "deposit" { cents(&movement.amount) } else { -cents(&movement.amount) })
                .sum();
            ReserveRow {
                id: reserve.id.clone(),
                name: reserve.name.clone(),
                currency: reserve.currency.clone(),
                balance: format_cents(balance),
                goal_percent: reserve.goal.as_deref().and_then(|goal| percent(balance.max(0), cents(goal))).map(|value| value.min(100.0)),
                goal: reserve.goal.clone(),
                saved_this_month: format_cents(month),
            }
        })
        .collect::<Vec<_>>();
    let mut totals: BTreeMap<String, (i128, i128)> = BTreeMap::new();
    for reserve in &rows {
        let entry = totals.entry(reserve.currency.clone()).or_default();
        entry.0 += cents(&reserve.balance);
        entry.1 += cents(&reserve.saved_this_month);
    }
    let mut totals = totals
        .into_iter()
        .map(|(currency, (balance, month))| SavingsTotal { currency, balance: format_cents(balance), saved_this_month: format_cents(month) })
        .collect::<Vec<_>>();
    totals.sort_by_key(|total| total.currency != "ARS");
    let reserve_names = reserves.iter().map(|reserve| (reserve.id.clone(), (reserve.name.clone(), reserve.currency.clone()))).collect::<HashMap<_, _>>();
    let movements = movements
        .into_iter()
        .take(30)
        .map(|movement| {
            let (reserve, currency) = reserve_names.get(&movement.reserve_id).cloned().unwrap_or_default();
            let exchange = movement.pesos.is_some();
            let title = match (exchange, movement.kind.as_str()) {
                (true, "deposit") => "Compra de dólares".to_string(),
                (true, _) => "Venta de dólares".to_string(),
                (false, "deposit") => "Guardaste".to_string(),
                (false, _) => "Sacaste".to_string(),
            };
            SavingsRow {
                id: movement.id,
                kind: if exchange { "exchange" } else { "savings" },
                title,
                reserve,
                direction: movement.kind,
                amount: movement.amount,
                currency,
                pesos: movement.pesos,
                date: movement.date,
                note: movement.note,
            }
        })
        .collect();
    Ok(SavingsView { reserves: rows, totals, dollars_in_pesos: None, movements, quotes: Vec::new(), quotes_error: None })
}

// ---------------------------------------------------------------------------
// Home
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct FinanceHomeSummary {
    expenses: Vec<Money>,
    expense_count: usize,
    income: Vec<Money>,
    /// What is left of the month: income minus expenses minus savings.
    left: Vec<Money>,
    /// What is still to pay this month and is known exactly (card installments).
    pending: Vec<Money>,
    /// What is still to pay without an amount yet: «2 servicios».
    pending_note: Option<String>,
    pending_count: usize,
    saved: Vec<Money>,
    /// The budgets in yellow or red this month, red first.
    budget_alerts: Vec<BudgetAlert>,
}

pub(crate) fn home_summary(app: &crate::host::AppHandle, context: &FinanceContext, month: &str) -> FinanceCommandResult<FinanceHomeSummary> {
    check_month(month)?;
    read(app, context, |connection| {
        let overview = overview(connection, month)?;
        let pick = |field: fn(&Balance) -> &String| {
            let mut totals = BTreeMap::new();
            for balance in &overview.balance {
                totals.insert(balance.currency.clone(), cents(field(balance)));
            }
            money_list(&totals)
        };
        Ok(FinanceHomeSummary {
            expenses: pick(|balance| &balance.expenses),
            expense_count: overview.pace.as_ref().map(|pace| pace.expense_count).unwrap_or(0),
            income: pick(|balance| &balance.income),
            left: pick(|balance| &balance.left),
            pending: overview.commitments.pending.clone(),
            pending_note: overview.commitments.pending_note.clone(),
            pending_count: overview.commitments.pending_count,
            saved: pick(|balance| &balance.saved),
            budget_alerts: overview.budget_alerts.clone(),
        })
    })
}

