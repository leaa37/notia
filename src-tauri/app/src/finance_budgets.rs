//! Presupuestos: un tope mensual por categoría de gasto y moneda, con dos
//! umbrales propios en porcentaje del tope: amarillo al llegar al primero y
//! rojo al pasar el segundo (80 % y 100 % si no se eligen otros).
//!
//! Lo gastado es lo que suman los gastos del mes en esa categoría (una
//! cuota de tarjeta cuenta el mes en que se paga). Cada escritura de
//! Finanzas dice, junto con lo que hizo, qué presupuestos quedaron en
//! amarillo o en rojo por lo que acaba de sumar ([`alerts_since`]): se avisa
//! en el momento de cargar, en la web, la app o el asistente. El Resumen los
//! muestra mientras sigan así ([`alerts_of`]).

use std::collections::{BTreeSet, HashMap};

use rusqlite::{params, Connection};
use serde::{Deserialize, Serialize};

use crate::finance::{current_month, format_cents, month_label, money_text, month_range};
use crate::finance_model::cents;

/// The thresholds a budget starts with, in percent of its limit.
pub(crate) const DEFAULT_WARNING: u32 = 80;
pub(crate) const DEFAULT_OVER: u32 = 100;
/// The highest threshold: ten times the limit.
pub(crate) const MAX_PERCENT: u32 = 999;

/// A budget against what its category spent in the month.
#[derive(Debug, Clone, Serialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct BudgetRow {
    pub id: String,
    pub category_id: String,
    pub category_name: String,
    pub currency: String,
    pub budget: String,
    pub spent: String,
    /// Budget minus spent; negative once it went over the limit.
    pub remaining: String,
    pub percent: f64,
    /// Yellow from this percent of the limit, reached.
    pub warning_percent: u32,
    /// Red past this percent of the limit.
    pub over_percent: u32,
    /// `ok`, `near` (yellow) or `over` (red).
    pub status: &'static str,
}

/// A budget in yellow or red, said for the person.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct BudgetAlert {
    pub budget_id: String,
    pub category: String,
    pub month: String,
    /// `near` (yellow) or `over` (red).
    pub status: String,
    /// «Ojo con Supermercado: llevás $ 85.000 de $ 100.000 (85 %).»
    pub text: String,
}

/// What each budgeted category spent, by currency and month (`YYYY-MM`).
pub(crate) type Spending = HashMap<(String, String, String), i128>;

/// What the categories with a budget spent, every month: what a change is
/// compared with. Without budgets it reads nothing.
pub(crate) fn budgeted_spending(connection: &Connection) -> rusqlite::Result<Spending> {
    let mut statement = connection.prepare(
        "SELECT m.category_id, m.currency, substr(m.date, 1, 7), m.amount FROM finance_movements m
         JOIN finance_budgets b ON b.category_id = m.category_id AND b.currency = m.currency
         WHERE m.kind = 'expense'",
    )?;
    let mut totals = Spending::new();
    for row in statement.query_map([], |row| Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?, row.get::<_, String>(2)?, row.get::<_, String>(3)?)))? {
        let (category, currency, month, amount) = row?;
        *totals.entry((category, currency, month)).or_insert(0) += cents(&amount);
    }
    Ok(totals)
}

fn spending(connection: &Connection, month: &str) -> rusqlite::Result<HashMap<(String, String), i128>> {
    let (from, to) = month_range(month).unwrap_or_default();
    let mut statement = connection.prepare(
        "SELECT category_id,currency,amount FROM finance_movements WHERE kind='expense' AND category_id IS NOT NULL AND date BETWEEN ?1 AND ?2",
    )?;
    let mut totals = HashMap::new();
    for row in statement.query_map(params![from, to], |row| Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?, row.get::<_, String>(2)?)))? {
        let (category, currency, amount) = row?;
        *totals.entry((category, currency)).or_insert(0) += cents(&amount);
    }
    Ok(totals)
}

fn percent(spent: i128, budget: i128) -> f64 {
    if budget <= 0 {
        return 0.0;
    }
    ((spent as f64 * 1000.0 / budget as f64).round()) / 10.0
}

/// Yellow when it reached `warning` percent of the limit; red when it went
/// past `over` percent.
fn status(spent: i128, budget: i128, warning: u32, over: u32) -> &'static str {
    if spent * 100 > budget * i128::from(over) {
        "over"
    } else if spent * 100 >= budget * i128::from(warning) {
        "near"
    } else {
        "ok"
    }
}

/// Every budget against what was spent in `month`.
pub(crate) fn budgets_of_month(connection: &Connection, month: &str) -> rusqlite::Result<Vec<BudgetRow>> {
    let spent = spending(connection, month)?;
    let mut statement = connection.prepare(
        "SELECT b.id,b.category_id,c.name,b.currency,b.amount,b.warning_percent,b.over_percent
         FROM finance_budgets b JOIN finance_categories c ON c.id=b.category_id
         ORDER BY c.name COLLATE NOCASE, b.currency",
    )?;
    let rows = statement
        .query_map([], |row| {
            Ok((
                row.get::<_, String>(0)?,
                row.get::<_, String>(1)?,
                row.get::<_, String>(2)?,
                row.get::<_, String>(3)?,
                row.get::<_, String>(4)?,
                row.get::<_, u32>(5)?,
                row.get::<_, u32>(6)?,
            ))
        })?
        .collect::<Result<Vec<_>, _>>()?;
    Ok(rows
        .into_iter()
        .map(|(id, category_id, category_name, currency, amount, warning_percent, over_percent)| {
            let budget = cents(&amount);
            let used = spent.get(&(category_id.clone(), currency.clone())).copied().unwrap_or(0);
            BudgetRow {
                id,
                category_id,
                category_name,
                currency,
                budget: format_cents(budget),
                spent: format_cents(used),
                remaining: format_cents(budget - used),
                percent: percent(used, budget),
                warning_percent,
                over_percent,
                status: status(used, budget, warning_percent, over_percent),
            }
        })
        .collect())
}

/// A percent as the screens show it: «85», «52,5».
pub(crate) fn percent_text(value: f64) -> String {
    let rounded = (value * 10.0).round() / 10.0;
    if rounded.fract() == 0.0 { format!("{rounded:.0}") } else { format!("{rounded:.1}").replace('.', ",") }
}

/// An amount that never breaks between its sign and its figure.
fn tight(money: String) -> String {
    money.replacen(' ', "\u{a0}", 1)
}

/// What a budget in yellow or red says. Amounts and percents keep together
/// (no-break spaces): the notice wraps on a phone. `month` names the month when the
/// person is not looking at it already (a past expense, from the form).
pub(crate) fn alert_text(row: &BudgetRow, month: Option<&str>) -> String {
    let spent_cents = cents(&row.spent);
    let budget_cents = cents(&row.budget);
    let spent = tight(money_text(spent_cents, &row.currency));
    let budget = tight(money_text(budget_cents, &row.currency));
    let percent = format!("{}\u{a0}%", percent_text(row.percent));
    let when = month.map(|month| format!(" en {}", month_label(month))).unwrap_or_default();
    let category = &row.category_name;
    match row.status {
        "over" if spent_cents > budget_cents => {
            format!("Te pasaste del presupuesto de {category}{when}: llevás {spent} de {budget} ({percent}).")
        }
        "over" => format!("{category} está en rojo{when}: llevás {spent} de {budget} ({percent})."),
        _ => format!("Ojo con {category}{when}: llevás {spent} de {budget} ({percent})."),
    }
}

fn alert(row: &BudgetRow, month: &str, named: Option<&str>) -> BudgetAlert {
    BudgetAlert {
        budget_id: row.id.clone(),
        category: row.category_name.clone(),
        month: month.to_string(),
        status: row.status.to_string(),
        text: alert_text(row, named),
    }
}

/// The budgets of `month` in yellow or red, the red ones first and then
/// the most spent: what the Resumen shows while they stay so.
pub(crate) fn alerts_of(rows: &[BudgetRow], month: &str) -> Vec<BudgetAlert> {
    let mut shown = rows.iter().filter(|row| row.status != "ok").collect::<Vec<_>>();
    shown.sort_by(|a, b| (a.status != "over", -a.percent).partial_cmp(&(b.status != "over", -b.percent)).unwrap_or(std::cmp::Ordering::Equal));
    shown.into_iter().map(|row| alert(row, month, None)).collect()
}

/// The budgets a change left in yellow or red: those whose category now
/// spent more than in `before`, in the month of what changed. A change that
/// only lowers the spending (a deletion, a smaller amount) says nothing.
pub(crate) fn alerts_since(connection: &Connection, before: &Spending) -> rusqlite::Result<Vec<BudgetAlert>> {
    let after = budgeted_spending(connection)?;
    let grew = |key: &(String, String, String)| after.get(key).copied().unwrap_or(0) > before.get(key).copied().unwrap_or(0);
    let months = after.keys().filter(|key| grew(key)).map(|(_, _, month)| month.clone()).collect::<BTreeSet<_>>();
    let current = current_month();
    let mut alerts = Vec::new();
    for month in months {
        let named = (month != current).then_some(month.as_str());
        for row in budgets_of_month(connection, &month)? {
            if row.status != "ok" && grew(&(row.category_id.clone(), row.currency.clone(), month.clone())) {
                alerts.push(alert(&row, &month, named));
            }
        }
    }
    Ok(alerts)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::finance::parse_cents;

    fn row(spent: &str, budget: &str, warning: u32, over: u32) -> BudgetRow {
        let (spent_cents, budget_cents) = (parse_cents(spent).unwrap(), parse_cents(budget).unwrap());
        BudgetRow {
            id: "b".into(),
            category_id: "c".into(),
            category_name: "Supermercado".into(),
            currency: "ARS".into(),
            budget: budget.into(),
            spent: spent.into(),
            remaining: format_cents(budget_cents - spent_cents),
            percent: percent(spent_cents, budget_cents),
            warning_percent: warning,
            over_percent: over,
            status: status(spent_cents, budget_cents, warning, over),
        }
    }

    #[test]
    fn each_budget_turns_yellow_and_red_where_it_says() {
        assert_eq!(row("79999.99", "100000", 80, 100).status, "ok");
        assert_eq!(row("80000", "100000", 80, 100).status, "near", "reaching the yellow line");
        assert_eq!(row("100000", "100000", 80, 100).status, "near", "reaching the limit is not passing it");
        assert_eq!(row("100000.01", "100000", 80, 100).status, "over");
        assert_eq!(row("60000", "100000", 60, 90).status, "near");
        assert_eq!(row("90000.01", "100000", 60, 90).status, "over", "red before the limit, as chosen");
        assert_eq!(row("105000", "100000", 90, 110).status, "near", "a margin past the limit");
        assert_eq!(row("85000", "100000", 80, 100).percent, 85.0);
    }

    #[test]
    fn the_notice_says_how_much_of_what() {
        let plain = |text: String| text.replace('\u{a0}', " ");
        assert_eq!(plain(alert_text(&row("85000", "100000", 80, 100), None)), "Ojo con Supermercado: llevás $ 85.000 de $ 100.000 (85 %).");
        assert_eq!(
            plain(alert_text(&row("120000", "100000", 80, 100), Some("2026-10"))),
            "Te pasaste del presupuesto de Supermercado en octubre 2026: llevás $ 120.000 de $ 100.000 (120 %)."
        );
        assert_eq!(plain(alert_text(&row("95000", "100000", 60, 90), None)), "Supermercado está en rojo: llevás $ 95.000 de $ 100.000 (95 %).");
        assert_eq!(alert_text(&row("85000", "100000", 80, 100), None), "Ojo con Supermercado: llevás $\u{a0}85.000 de $\u{a0}100.000 (85\u{a0}%).", "kept together");
    }
}
