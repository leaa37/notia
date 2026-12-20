//! Lectura de Finanzas: los registros guardados y lo que se calcula de
//! ellos (las cuotas de cada compra con tarjeta, el estado de cada préstamo
//! y de cada servicio en un mes, el saldo de cada reserva).
//!
//! Nada de esto se guarda: una cuota existe porque la compra tiene cuotas,
//! y está pagada si hay un gasto que la paga.

use std::collections::HashMap;

use rusqlite::{params, Connection, OptionalExtension, Params, Row};
use serde::Serialize;

use crate::finance::{add_months, current_month, installment_amounts, months_between, parse_cents};

pub(crate) type ReadResult<T> = rusqlite::Result<T>;

fn rows<T, P: Params>(connection: &Connection, sql: &str, params: P, map: impl FnMut(&Row<'_>) -> rusqlite::Result<T>) -> ReadResult<Vec<T>> {
    let mut statement = connection.prepare(sql)?;
    let rows = statement.query_map(params, map)?.collect::<Result<Vec<_>, _>>()?;
    Ok(rows)
}

pub(crate) fn cents(value: &str) -> i128 {
    parse_cents(value).unwrap_or_default()
}

// ---------------------------------------------------------------------------
// Records
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Serialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct Category {
    pub id: String,
    pub name: String,
    /// `expense` or `income`.
    pub kind: String,
}

#[derive(Debug, Clone, Serialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct Named {
    pub id: String,
    pub name: String,
}

/// A service is only its name: what it costs is what each month's payment says.
#[derive(Debug, Clone, Serialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct Service {
    pub id: String,
    pub name: String,
}

#[derive(Debug, Clone, Serialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct Loan {
    pub id: String,
    pub name: String,
    pub currency: String,
    /// What is paid in all: what was lent plus its interest. Divided in
    /// the installments, it is what each one costs.
    pub amount: String,
    pub installment_count: u32,
    /// The month of the first installment (`YYYY-MM`).
    pub first_month: String,
}

#[derive(Debug, Clone, Serialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct CardPurchase {
    pub id: String,
    pub card_id: String,
    pub name: String,
    pub category_id: Option<String>,
    pub currency: String,
    /// What the purchase costs in all, interest included.
    pub total: String,
    pub installment_count: u32,
    pub first_month: String,
    pub created_at: String,
}

#[derive(Debug, Clone, Serialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct Movement {
    pub id: String,
    /// `expense` or `income`.
    pub kind: String,
    pub name: String,
    pub category_id: Option<String>,
    pub amount: String,
    pub currency: String,
    pub date: String,
    pub service_id: Option<String>,
    pub service_month: Option<String>,
    pub card_purchase_id: Option<String>,
    pub loan_id: Option<String>,
    pub installment_number: Option<u32>,
    /// The taxes of a card's summary: the card and the month (`YYYY-MM`).
    pub card_id: Option<String>,
    pub card_month: Option<String>,
    pub source: String,
    pub created_at: String,
}

impl Movement {
    /// It pays something: an installment, a service's month or a card's taxes.
    pub fn is_payment(&self) -> bool {
        self.card_purchase_id.is_some() || self.loan_id.is_some() || self.service_id.is_some() || self.card_id.is_some()
    }
}

#[derive(Debug, Clone, Serialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct Reserve {
    pub id: String,
    pub name: String,
    pub currency: String,
    pub goal: Option<String>,
}

#[derive(Debug, Clone, Serialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct SavingsMovement {
    pub id: String,
    pub reserve_id: String,
    /// `deposit` or `withdrawal`.
    pub kind: String,
    /// In the reserve's currency.
    pub amount: String,
    /// Pesos paid for dollars bought, or received for dollars sold.
    pub pesos: Option<String>,
    pub date: String,
    pub note: String,
}

#[derive(Debug, Clone, Serialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct Budget {
    pub id: String,
    pub category_id: String,
    pub currency: String,
    pub amount: String,
    pub warning_percent: u32,
    pub over_percent: u32,
}

pub(crate) fn list_categories(connection: &Connection) -> ReadResult<Vec<Category>> {
    rows(connection, "SELECT id,name,kind FROM finance_categories ORDER BY kind DESC, name COLLATE NOCASE", [], |row| {
        Ok(Category { id: row.get(0)?, name: row.get(1)?, kind: row.get(2)? })
    })
}

fn list_named(connection: &Connection, table: &str) -> ReadResult<Vec<Named>> {
    rows(connection, &format!("SELECT id,name FROM {table} ORDER BY name COLLATE NOCASE"), [], |row| Ok(Named { id: row.get(0)?, name: row.get(1)? }))
}


pub(crate) fn list_cards(connection: &Connection) -> ReadResult<Vec<Named>> {
    list_named(connection, "finance_cards")
}

pub(crate) fn list_services(connection: &Connection) -> ReadResult<Vec<Service>> {
    rows(connection, "SELECT id,name FROM finance_services ORDER BY name COLLATE NOCASE", [], |row| Ok(Service { id: row.get(0)?, name: row.get(1)? }))
}

fn loan_from(row: &Row<'_>) -> rusqlite::Result<Loan> {
    Ok(Loan {
        id: row.get(0)?,
        name: row.get(1)?,
        currency: row.get(2)?,
        amount: row.get(3)?,
        installment_count: row.get(4)?,
        first_month: row.get(5)?,
    })
}

const LOAN_COLUMNS: &str = "id,name,currency,amount,installment_count,first_month";

pub(crate) fn list_loans(connection: &Connection) -> ReadResult<Vec<Loan>> {
    rows(connection, &format!("SELECT {LOAN_COLUMNS} FROM finance_loans ORDER BY name COLLATE NOCASE"), [], loan_from)
}

pub(crate) fn load_loan(connection: &Connection, id: &str) -> ReadResult<Option<Loan>> {
    connection.query_row(&format!("SELECT {LOAN_COLUMNS} FROM finance_loans WHERE id=?1"), [id], loan_from).optional()
}

fn purchase_from(row: &Row<'_>) -> rusqlite::Result<CardPurchase> {
    Ok(CardPurchase {
        id: row.get(0)?,
        card_id: row.get(1)?,
        name: row.get(2)?,
        category_id: row.get(3)?,
        currency: row.get(4)?,
        total: row.get(5)?,
        installment_count: row.get(6)?,
        first_month: row.get(7)?,
        created_at: row.get(8)?,
    })
}

const PURCHASE_COLUMNS: &str = "id,card_id,name,category_id,currency,total,installment_count,first_month,created_at";

pub(crate) fn list_purchases(connection: &Connection) -> ReadResult<Vec<CardPurchase>> {
    rows(
        connection,
        &format!("SELECT {PURCHASE_COLUMNS} FROM finance_card_purchases ORDER BY first_month DESC, created_at DESC"),
        [],
        purchase_from,
    )
}

const MOVEMENT_COLUMNS: &str =
    "id,kind,name,category_id,amount,currency,date,service_id,service_month,card_purchase_id,loan_id,installment_number,source,created_at,card_id,card_month";

fn movement_from(row: &Row<'_>) -> rusqlite::Result<Movement> {
    Ok(Movement {
        id: row.get(0)?,
        kind: row.get(1)?,
        name: row.get(2)?,
        category_id: row.get(3)?,
        amount: row.get(4)?,
        currency: row.get(5)?,
        date: row.get(6)?,
        service_id: row.get(7)?,
        service_month: row.get(8)?,
        card_purchase_id: row.get(9)?,
        loan_id: row.get(10)?,
        installment_number: row.get(11)?,
        source: row.get(12)?,
        created_at: row.get(13)?,
        card_id: row.get(14)?,
        card_month: row.get(15)?,
    })
}

pub(crate) fn load_movement(connection: &Connection, id: &str) -> ReadResult<Option<Movement>> {
    connection.query_row(&format!("SELECT {MOVEMENT_COLUMNS} FROM finance_movements WHERE id=?1"), [id], movement_from).optional()
}

/// The movements between two dates, the most recent first.
pub(crate) fn movements_between(connection: &Connection, from: &str, to: &str) -> ReadResult<Vec<Movement>> {
    rows(
        connection,
        &format!("SELECT {MOVEMENT_COLUMNS} FROM finance_movements WHERE date BETWEEN ?1 AND ?2 ORDER BY date DESC, created_at DESC"),
        params![from, to],
        movement_from,
    )
}

/// Every payment of a card purchase, loan or service.
fn payments(connection: &Connection, column: &str) -> ReadResult<Vec<Movement>> {
    rows(
        connection,
        &format!("SELECT {MOVEMENT_COLUMNS} FROM finance_movements WHERE {column} IS NOT NULL ORDER BY date, created_at"),
        [],
        movement_from,
    )
}

pub(crate) fn list_reserves(connection: &Connection) -> ReadResult<Vec<Reserve>> {
    rows(connection, "SELECT id,name,currency,goal FROM finance_reserves ORDER BY currency, name COLLATE NOCASE", [], |row| {
        Ok(Reserve { id: row.get(0)?, name: row.get(1)?, currency: row.get(2)?, goal: row.get(3)? })
    })
}

const SAVINGS_COLUMNS: &str = "id,reserve_id,kind,amount,pesos,date,note";

fn savings_from(row: &Row<'_>) -> rusqlite::Result<SavingsMovement> {
    Ok(SavingsMovement {
        id: row.get(0)?,
        reserve_id: row.get(1)?,
        kind: row.get(2)?,
        amount: row.get(3)?,
        pesos: row.get(4)?,
        date: row.get(5)?,
        note: row.get(6)?,
    })
}

pub(crate) fn list_savings_movements(connection: &Connection) -> ReadResult<Vec<SavingsMovement>> {
    rows(connection, &format!("SELECT {SAVINGS_COLUMNS} FROM finance_savings_movements ORDER BY date DESC, created_at DESC"), [], savings_from)
}

pub(crate) fn load_savings_movement(connection: &Connection, id: &str) -> ReadResult<Option<SavingsMovement>> {
    connection.query_row(&format!("SELECT {SAVINGS_COLUMNS} FROM finance_savings_movements WHERE id=?1"), [id], savings_from).optional()
}

pub(crate) fn list_budgets(connection: &Connection) -> ReadResult<Vec<Budget>> {
    rows(
        connection,
        "SELECT b.id,b.category_id,b.currency,b.amount,b.warning_percent,b.over_percent FROM finance_budgets b
         JOIN finance_categories c ON c.id=b.category_id ORDER BY c.name COLLATE NOCASE, b.currency",
        [],
        |row| Ok(Budget { id: row.get(0)?, category_id: row.get(1)?, currency: row.get(2)?, amount: row.get(3)?, warning_percent: row.get(4)?, over_percent: row.get(5)? }),
    )
}

// ---------------------------------------------------------------------------
// Card purchases and their installments
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Serialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct Payment {
    pub movement_id: String,
    pub date: String,
    pub amount: String,
}

impl Payment {
    fn of(movement: &Movement) -> Self {
        Payment { movement_id: movement.id.clone(), date: movement.date.clone(), amount: movement.amount.clone() }
    }

    /// An installment of a month before a projected one: paid on paper, in
    /// its month, with what it should cost. It has no movement and no date.
    fn assumed(amount: &str) -> Self {
        Payment { movement_id: String::new(), date: String::new(), amount: amount.to_string() }
    }
}

/// A month after the current one is a projection: what it shows assumes
/// every installment before it is paid in its own month.
pub(crate) fn is_projected(month: &str) -> bool {
    month > current_month().as_str()
}

/// The unpaid installments before a projected `month` count as paid in
/// their months; another month leaves the installments as they are.
fn assume_paid_before<'a>(month: &str, installments: impl Iterator<Item = (&'a str, &'a str, &'a mut Option<Payment>)>) -> usize {
    if !is_projected(month) {
        return 0;
    }
    let mut assumed = 0;
    for (due, amount, paid) in installments {
        if due < month && paid.is_none() {
            *paid = Some(Payment::assumed(amount));
            assumed += 1;
        }
    }
    assumed
}

#[derive(Debug, Clone, Serialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct Installment {
    pub number: u32,
    pub month: String,
    pub amount: String,
    pub paid: Option<Payment>,
}

/// A card purchase with its installments and what is paid.
#[derive(Debug, Clone, Serialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct PurchaseState {
    #[serde(flatten)]
    pub purchase: CardPurchase,
    pub installments: Vec<Installment>,
    pub paid_count: u32,
    /// What is left to pay, by the installments' amounts.
    pub remaining: String,
    pub finished: bool,
}

impl PurchaseState {
    pub(crate) fn installment(&self, number: u32) -> Option<&Installment> {
        self.installments.iter().find(|installment| installment.number == number)
    }

    pub(crate) fn last_month(&self) -> String {
        add_months(&self.purchase.first_month, self.purchase.installment_count as i32 - 1)
    }
}

/// Every purchase with its installments; a payment that is not there (the
/// purchase shrank) is ignored.
pub(crate) fn purchase_states(connection: &Connection) -> ReadResult<Vec<PurchaseState>> {
    let mut paid: HashMap<(String, u32), Movement> = HashMap::new();
    for movement in payments(connection, "card_purchase_id")? {
        if let (Some(purchase), Some(number)) = (movement.card_purchase_id.clone(), movement.installment_number) {
            paid.insert((purchase, number), movement);
        }
    }
    Ok(list_purchases(connection)?.into_iter().map(|purchase| purchase_state(purchase, &paid)).collect())
}

fn purchase_state(purchase: CardPurchase, paid: &HashMap<(String, u32), Movement>) -> PurchaseState {
    let amounts = installment_amounts(cents(&purchase.total), purchase.installment_count);
    let installments = amounts
        .iter()
        .enumerate()
        .map(|(index, amount)| {
            let number = index as u32 + 1;
            Installment {
                number,
                month: add_months(&purchase.first_month, index as i32),
                amount: crate::finance::format_cents(*amount),
                paid: paid.get(&(purchase.id.clone(), number)).map(Payment::of),
            }
        })
        .collect::<Vec<_>>();
    with_totals(purchase, installments)
}

fn with_totals(purchase: CardPurchase, installments: Vec<Installment>) -> PurchaseState {
    let paid_count = installments.iter().filter(|installment| installment.paid.is_some()).count() as u32;
    let remaining: i128 = installments.iter().filter(|installment| installment.paid.is_none()).map(|installment| cents(&installment.amount)).sum();
    PurchaseState {
        finished: paid_count == purchase.installment_count,
        purchase,
        installments,
        paid_count,
        remaining: crate::finance::format_cents(remaining),
    }
}

/// The purchases as they will stand in `month` (see [`is_projected`]).
pub(crate) fn purchases_in(states: Vec<PurchaseState>, month: &str) -> Vec<PurchaseState> {
    states
        .into_iter()
        .map(|mut state| {
            let assumed = assume_paid_before(month, state.installments.iter_mut().map(|installment| (installment.month.as_str(), installment.amount.as_str(), &mut installment.paid)));
            if assumed == 0 { state } else { with_totals(state.purchase, state.installments) }
        })
        .collect()
}

pub(crate) fn purchase_state_of(connection: &Connection, id: &str) -> ReadResult<Option<PurchaseState>> {
    Ok(purchase_states(connection)?.into_iter().find(|state| state.purchase.id == id))
}

/// One installment of a card, for the month's list.
#[derive(Debug, Clone, Serialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct CardInstallment {
    pub purchase_id: String,
    pub name: String,
    pub category_id: Option<String>,
    pub currency: String,
    pub number: u32,
    pub count: u32,
    pub month: String,
    pub amount: String,
    pub paid: Option<Payment>,
    /// From an earlier month and still unpaid.
    pub late: bool,
}

/// What a card asks in `month`: its installments due that month and, up to
/// the current month, the earlier ones still unpaid. A later month asks only
/// its own: the ones between now and then are paid in their months.
pub(crate) fn card_installments(states: &[PurchaseState], card_id: &str, month: &str) -> Vec<CardInstallment> {
    let carries_late = !is_projected(month);
    let mut due = Vec::new();
    for state in states.iter().filter(|state| state.purchase.card_id == card_id) {
        for installment in &state.installments {
            let late = carries_late && installment.month.as_str() < month && installment.paid.is_none();
            if installment.month == month || late {
                due.push(CardInstallment {
                    purchase_id: state.purchase.id.clone(),
                    name: state.purchase.name.clone(),
                    category_id: state.purchase.category_id.clone(),
                    currency: state.purchase.currency.clone(),
                    number: installment.number,
                    count: state.purchase.installment_count,
                    month: installment.month.clone(),
                    amount: installment.amount.clone(),
                    paid: installment.paid.clone(),
                    late,
                });
            }
        }
    }
    due.sort_by(|a, b| (!a.late, &a.month, &a.name, a.number).cmp(&(!b.late, &b.month, &b.name, b.number)));
    due
}

// ---------------------------------------------------------------------------
// Loans
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Serialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct LoanInstallment {
    pub number: u32,
    pub month: String,
    /// What it should cost: the total in equal installments (the cents that
    /// do not divide go to the first). The payment says what it did cost.
    pub amount: String,
    pub paid: Option<Payment>,
}

#[derive(Debug, Clone, Serialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct LoanState {
    #[serde(flatten)]
    pub loan: Loan,
    pub installments: Vec<LoanInstallment>,
    pub paid_count: u32,
    pub total_paid: String,
    /// What the last payment was: the amount the next one starts from.
    pub last_paid: Option<String>,
    /// The first installment not paid yet.
    pub next_number: Option<u32>,
    pub finished: bool,
}

impl LoanState {
    /// The installment that falls in `month`, if the loan runs then.
    pub(crate) fn installment_of(&self, month: &str) -> Option<&LoanInstallment> {
        let offset = months_between(&self.loan.first_month, month);
        (offset >= 0).then(|| self.installments.get(offset as usize)).flatten()
    }

    /// The installments before `month` still unpaid: late in that month.
    pub(crate) fn unpaid_before(&self, month: &str) -> Vec<&LoanInstallment> {
        self.installments.iter().filter(|installment| installment.month.as_str() < month && installment.paid.is_none()).collect()
    }

    /// What is still to pay: the unpaid installments, by what they should cost.
    pub(crate) fn remaining(&self) -> i128 {
        self.installments.iter().filter(|installment| installment.paid.is_none()).map(|installment| cents(&installment.amount)).sum()
    }
}

/// The loans as they will stand in `month` (see [`is_projected`]): what is
/// paid on paper counts in `paid_count` and `total_paid`.
pub(crate) fn loans_in(states: Vec<LoanState>, month: &str) -> Vec<LoanState> {
    states
        .into_iter()
        .map(|mut state| {
            let before: i128 = state.installments.iter().filter(|installment| installment.paid.is_none()).map(|installment| cents(&installment.amount)).sum();
            let assumed = assume_paid_before(month, state.installments.iter_mut().map(|installment| (installment.month.as_str(), installment.amount.as_str(), &mut installment.paid)));
            if assumed > 0 {
                let assumed_amount = before - state.remaining();
                state.paid_count += assumed as u32;
                state.total_paid = crate::finance::format_cents(cents(&state.total_paid) + assumed_amount);
                state.next_number = state.installments.iter().find(|installment| installment.paid.is_none()).map(|installment| installment.number);
                state.finished = state.next_number.is_none();
            }
            state
        })
        .collect()
}

pub(crate) fn loan_states(connection: &Connection) -> ReadResult<Vec<LoanState>> {
    let mut paid: HashMap<String, Vec<Movement>> = HashMap::new();
    for movement in payments(connection, "loan_id")? {
        if let Some(loan) = movement.loan_id.clone() {
            paid.entry(loan).or_default().push(movement);
        }
    }
    Ok(list_loans(connection)?
        .into_iter()
        .map(|loan| {
            let payments = paid.remove(&loan.id).unwrap_or_default();
            loan_state(loan, &payments)
        })
        .collect())
}

fn loan_state(loan: Loan, payments: &[Movement]) -> LoanState {
    let amounts = installment_amounts(cents(&loan.amount), loan.installment_count);
    let installments = (1..=loan.installment_count)
        .zip(amounts)
        .map(|(number, amount)| LoanInstallment {
            number,
            month: add_months(&loan.first_month, number as i32 - 1),
            amount: crate::finance::format_cents(amount),
            paid: payments.iter().find(|movement| movement.installment_number == Some(number)).map(Payment::of),
        })
        .collect::<Vec<_>>();
    let paid = payments.iter().filter(|movement| movement.installment_number.is_some_and(|number| number <= loan.installment_count)).collect::<Vec<_>>();
    let total_paid: i128 = paid.iter().map(|movement| cents(&movement.amount)).sum();
    let last_paid = paid.iter().max_by(|a, b| (&a.date, &a.created_at).cmp(&(&b.date, &b.created_at))).map(|movement| movement.amount.clone());
    let next_number = installments.iter().find(|installment| installment.paid.is_none()).map(|installment| installment.number);
    LoanState {
        paid_count: paid.len() as u32,
        total_paid: crate::finance::format_cents(total_paid),
        last_paid,
        finished: next_number.is_none(),
        next_number,
        installments,
        loan,
    }
}

pub(crate) fn loan_state_of(connection: &Connection, id: &str) -> ReadResult<Option<LoanState>> {
    let Some(loan) = load_loan(connection, id)? else { return Ok(None) };
    let payments = rows(
        connection,
        &format!("SELECT {MOVEMENT_COLUMNS} FROM finance_movements WHERE loan_id=?1 ORDER BY date, created_at"),
        [id],
        movement_from,
    )?;
    Ok(Some(loan_state(loan, &payments)))
}

// ---------------------------------------------------------------------------
// Services
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Serialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct ServiceMonth {
    #[serde(flatten)]
    pub service: Service,
    /// The payment of the month, if there is one: its amount is the only one shown.
    pub paid: Option<Payment>,
    pub currency: Option<String>,
}

/// Each service in `month`: from the month it was created on (or paid).
pub(crate) fn services_of_month(connection: &Connection, month: &str) -> ReadResult<Vec<ServiceMonth>> {
    let all = payments(connection, "service_id")?;
    let since = rows(
        connection,
        "SELECT id, strftime('%Y-%m', CAST(created_at AS INTEGER), 'unixepoch', 'localtime') FROM finance_services",
        [],
        |row| Ok((row.get::<_, String>(0)?, row.get::<_, Option<String>>(1)?)),
    )?
    .into_iter()
    .collect::<HashMap<_, _>>();
    Ok(list_services(connection)?
        .into_iter()
        .filter_map(|service| {
            let paid = all.iter().find(|movement| movement.service_id.as_deref() == Some(service.id.as_str()) && movement.service_month.as_deref() == Some(month));
            let created = since.get(&service.id).cloned().flatten().unwrap_or_default();
            (created.as_str() <= month || paid.is_some()).then(|| ServiceMonth {
                currency: paid.map(|movement| movement.currency.clone()),
                paid: paid.map(Payment::of),
                service,
            })
        })
        .collect())
}

/// The taxes of a card's summary in a month (stamps and other charges added
/// to the installments): paid with what they cost, as a service.
#[derive(Debug, Clone, Serialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct CardTaxes {
    pub paid: Option<Payment>,
    /// The payment's, or pesos before paying.
    pub currency: String,
}

/// Every payment of a card's taxes.
pub(crate) fn card_taxes_payments(connection: &Connection) -> ReadResult<Vec<Movement>> {
    payments(connection, "card_id")
}

/// What a card asks of taxes in `month`: only when that month's summary has
/// installments of the card (or the taxes were paid already). Without a
/// summary there is nothing to pay, and nothing shows.
pub(crate) fn card_taxes_of(states: &[PurchaseState], taxes: &[Movement], card_id: &str, month: &str) -> Option<CardTaxes> {
    let paid = taxes.iter().find(|movement| movement.card_id.as_deref() == Some(card_id) && movement.card_month.as_deref() == Some(month));
    let summary = states.iter().filter(|state| state.purchase.card_id == card_id).any(|state| state.installments.iter().any(|installment| installment.month == month));
    (summary || paid.is_some()).then(|| CardTaxes { paid: paid.map(Payment::of), currency: paid.map_or_else(|| "ARS".to_string(), |movement| movement.currency.clone()) })
}

/// The last taxes paid of a card, to remind what they were (never as what they will be).
pub(crate) fn last_card_taxes(connection: &Connection, card_id: &str) -> ReadResult<Option<(String, String)>> {
    connection
        .query_row(
            "SELECT amount,currency FROM finance_movements WHERE card_id=?1 ORDER BY card_month DESC, date DESC, created_at DESC LIMIT 1",
            [card_id],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .optional()
}

/// The last payment of a service, to remind what it was (never as what it will be).
pub(crate) fn last_service_payment(connection: &Connection, service_id: &str) -> ReadResult<Option<(String, String)>> {
    connection
        .query_row(
            "SELECT amount,currency FROM finance_movements WHERE service_id=?1 ORDER BY service_month DESC, date DESC, created_at DESC LIMIT 1",
            [service_id],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .optional()
}

/// What a service or a card's taxes should cost in a month still to come:
/// what its last payment did cost. Only an estimate, for projected months
/// and «Métricas»: never shown as what was paid.
#[derive(Debug, Clone, Serialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct Estimate {
    pub amount: String,
    pub currency: String,
    /// The month of the payment it repeats.
    pub month: String,
}

/// The estimate of every service and of every card's taxes.
pub(crate) struct Estimates {
    pub services: HashMap<String, Estimate>,
    pub card_taxes: HashMap<String, Estimate>,
}

/// Each estimate repeats the last payment up to `current`: the one of
/// `current` if it is paid, if not the one before. A payment made ahead,
/// for a later month, does not count.
pub(crate) fn estimates(connection: &Connection, current: &str) -> ReadResult<Estimates> {
    let services = payments(connection, "service_id")?;
    let taxes = card_taxes_payments(connection)?;
    Ok(Estimates {
        services: last_payments(&services, |movement| movement.service_id.as_deref().zip(movement.service_month.as_deref()), current),
        card_taxes: last_payments(&taxes, |movement| movement.card_id.as_deref().zip(movement.card_month.as_deref()), current),
    })
}

/// By what each payment pays (`key`: its id and its month), the last one up
/// to `current`. `payments` come by date, so a later one of the same month wins.
fn last_payments<'a>(payments: &'a [Movement], key: impl Fn(&'a Movement) -> Option<(&'a str, &'a str)>, current: &str) -> HashMap<String, Estimate> {
    let mut last: HashMap<String, Estimate> = HashMap::new();
    for movement in payments {
        let Some((id, month)) = key(movement).filter(|(_, month)| *month <= current) else { continue };
        if last.get(id).is_none_or(|estimate| estimate.month.as_str() <= month) {
            last.insert(id.to_string(), Estimate { amount: movement.amount.clone(), currency: movement.currency.clone(), month: month.to_string() });
        }
    }
    last
}

// ---------------------------------------------------------------------------
// Savings
// ---------------------------------------------------------------------------

/// What a reserve holds: deposits minus withdrawals.
pub(crate) fn reserve_balances(connection: &Connection) -> ReadResult<HashMap<String, i128>> {
    let mut balances = HashMap::new();
    for movement in list_savings_movements(connection)? {
        let amount = cents(&movement.amount);
        *balances.entry(movement.reserve_id).or_insert(0) += if movement.kind == "deposit" { amount } else { -amount };
    }
    Ok(balances)
}

/// What went to savings in each currency between two dates, net of what
/// came back: a deposit or withdrawal counts in the reserve's currency, and
/// buying or selling dollars counts the pesos.
pub(crate) fn saved_between(connection: &Connection, from: &str, to: &str) -> ReadResult<HashMap<String, i128>> {
    let reserves = list_reserves(connection)?.into_iter().map(|reserve| (reserve.id, reserve.currency)).collect::<HashMap<_, _>>();
    let mut saved: HashMap<String, i128> = HashMap::new();
    for movement in list_savings_movements(connection)?.into_iter().filter(|movement| movement.date.as_str() >= from && movement.date.as_str() <= to) {
        let sign = if movement.kind == "deposit" { 1 } else { -1 };
        match movement.pesos.as_deref() {
            Some(pesos) => *saved.entry("ARS".into()).or_default() += sign * cents(pesos),
            None => {
                let currency = reserves.get(&movement.reserve_id).cloned().unwrap_or_else(|| "ARS".into());
                *saved.entry(currency).or_default() += sign * cents(&movement.amount);
            }
        }
    }
    Ok(saved)
}
