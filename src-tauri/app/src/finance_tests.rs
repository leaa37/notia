//! Pruebas de Finanzas de punta a punta sobre una base en memoria: lo que
//! se carga con [`finance_ops::apply`] y lo que muestran las vistas.

use serde_json::{json, Value};

use crate::finance::{add_months, current_month, today};
use crate::finance_forms as forms;
use crate::finance_model as model;
use crate::finance_ops::{self as ops, Applied, OpError, Values};
use crate::finance_screen as screen;

fn database() -> rusqlite::Connection {
    crate::finance::tests::database()
}

fn values(value: Value) -> Values {
    value.as_object().cloned().unwrap_or_default()
}

fn apply(connection: &rusqlite::Connection, kind: &str, id: Option<&str>, value: Value) -> Applied {
    ops::apply(connection, "manual", kind, id, "save", &values(value)).unwrap_or_else(|error| panic!("{kind}: {error:?}"))
}

fn rejected(connection: &rusqlite::Connection, kind: &str, value: Value) -> Vec<String> {
    match ops::apply(connection, "manual", kind, None, "save", &values(value)) {
        Err(OpError::Rejected { errors, message }) => {
            if errors.is_empty() { vec![message] } else { errors.into_keys().collect() }
        }
        other => panic!("{kind} should be rejected: {other:?}"),
    }
}

fn delete(connection: &rusqlite::Connection, kind: &str, id: &str) -> Applied {
    ops::apply(connection, "manual", kind, Some(id), "delete", &Values::new()).unwrap_or_else(|error| panic!("delete {kind}: {error:?}"))
}

fn id(applied: Applied) -> String {
    applied.saved_id.expect("saved id")
}

fn count(connection: &rusqlite::Connection, sql: &str) -> i64 {
    connection.query_row(sql, [], |row| row.get(0)).expect(sql)
}

#[test]
fn an_expense_is_a_name_an_amount_and_a_category() {
    let connection = database();
    let saved = apply(&connection, "expense", None, json!({ "name": "Nafta", "amount": "45.000", "categoryId": "transporte" }));
    assert_eq!(saved.message, "Gasto guardado: Nafta · $ 45.000 · Transporte");
    let movement = model::load_movement(&connection, saved.saved_id.as_deref().unwrap()).unwrap().unwrap();
    assert_eq!((movement.amount.as_str(), movement.currency.as_str(), movement.date), ("45000.00", "ARS", today()));
    assert!(saved.undo.is_some_and(|undo| undo.action == "delete"));

    let mut missing = rejected(&connection, "expense", json!({ "amount": "100" }));
    missing.sort();
    assert_eq!(missing, ["name"]);
    assert_eq!(rejected(&connection, "expense", json!({ "name": "x", "amount": "0", "categoryId": "Otros" })), ["amount"]);
    assert_eq!(rejected(&connection, "expense", json!({ "name": "x", "amount": "10" })), ["categoryId"]);
    assert_eq!(rejected(&connection, "expense", json!({ "name": "x", "amount": "10", "categoryId": "Sueldo" })), ["categoryId"], "an income category");

    let id = movement.id;
    apply(&connection, "expense", Some(&id), json!({ "name": "Nafta YPF", "amount": "46000", "categoryId": "category-transport", "currency": "USD" }));
    let edited = model::load_movement(&connection, &id).unwrap().unwrap();
    assert_eq!((edited.name.as_str(), edited.currency.as_str()), ("Nafta YPF", "USD"));
    delete(&connection, "movement", &id);
    assert_eq!(count(&connection, "SELECT COUNT(*) FROM finance_movements"), 0);
}

#[test]
fn the_salary_is_only_what_was_paid() {
    let connection = database();
    let saved = apply(&connection, "salary", None, json!({ "amount": "1.500.000" }));
    assert!(saved.message.starts_with("Sueldo guardado: $ 1.500.000"), "{}", saved.message);
    let catalog = forms::catalog(&connection).unwrap();
    let form = forms::build(&connection, &catalog, "salary", None, &Values::new()).unwrap().unwrap();
    let keys = form.fields.iter().map(|field| field.key.as_str()).collect::<Vec<_>>();
    assert_eq!(keys, ["amount", "date"], "no gross, deductions, concepts or employer");
    assert_eq!(form.fields[0].value, json!("1500000"), "it starts from the last salary");
    let edit = forms::build(&connection, &catalog, "movement", saved.saved_id.as_deref(), &Values::new()).unwrap().unwrap();
    assert_eq!(edit.kind, "salary");
    let view = screen::overview(&connection, &current_month()).unwrap();
    assert_eq!((view.balance[0].salary.as_str(), view.balance[0].left.as_str()), ("1500000.00", "1500000.00"));
}

#[test]
fn a_card_purchase_is_paid_installment_by_installment() {
    let connection = database();
    let month = current_month();
    let card = id(apply(&connection, "card", None, json!({ "name": "Visa" })));
    let saved = apply(
        &connection,
        "card-purchase",
        None,
        json!({ "cardId": "visa", "name": "Heladera", "total": "100000", "installmentCount": 3, "categoryId": "Hogar", "firstMonth": month }),
    );
    assert_eq!(saved.message, format!("Compra con Visa guardada: Heladera · $ 100.000 en 3 cuotas de $ 33.333,33 desde {}.", crate::finance::month_label(&month)));
    let purchase = id(saved);
    let states = model::purchase_states(&connection).unwrap();
    let amounts = states[0].installments.iter().map(|installment| installment.amount.as_str()).collect::<Vec<_>>();
    assert_eq!(amounts, ["33333.34", "33333.33", "33333.33"], "they add up to the total");

    // Nothing counts as spent until it is paid.
    assert_eq!(screen::overview(&connection, &month).unwrap().balance.len(), 0);
    let payments = screen::payments(&connection, &month).unwrap();
    assert_eq!(payments.cards[0].installments.len(), 1);
    assert_eq!(payments.cards[0].pending_count, 1);
    assert_eq!(payments.cards[0].debt[0].amount, "100000.00");

    // Paying the month pays what is due; again, there is nothing left.
    let paid = apply(&connection, "card-payment", None, json!({ "cardId": card }));
    assert_eq!(paid.message, "Cuota de Visa pagada: $ 33.333,34.");
    let undo = paid.undo.clone().expect("undo");
    assert_eq!(undo.kind, "movements");
    let movement = model::load_movement(&connection, paid.saved_id.as_deref().unwrap()).unwrap().unwrap();
    assert_eq!((movement.name.as_str(), movement.category_id.as_deref()), ("Heladera · cuota 1/3", Some("category-home")));
    assert_eq!(rejected(&connection, "card-payment", json!({ "cardId": card })).len(), 1);
    let view = screen::overview(&connection, &month).unwrap();
    assert_eq!(view.balance[0].expenses, "33333.34", "the installment counts the month it is paid");

    // Undoing the payment leaves it pending again.
    ops::apply(&connection, "manual", &undo.kind, None, &undo.action, &undo.values).expect("undo");
    assert_eq!(screen::payments(&connection, &month).unwrap().cards[0].pending_count, 1);

    // A later month asks only its own installment; it can be paid ahead.
    let next = add_months(&month, 1);
    let due = screen::payments(&connection, &next).unwrap().cards[0].installments.clone();
    assert_eq!(due.iter().map(|installment| (installment.number, installment.late)).collect::<Vec<_>>(), [(2, false)]);
    apply(&connection, "card-payment", None, json!({ "cardId": "Visa", "installments": [format!("{purchase}:2")] }));
    assert_eq!(rejected(&connection, "card-payment", json!({ "cardId": card, "installments": [format!("{purchase}:2")] })).len(), 1, "paid already");
    assert_eq!(rejected(&connection, "card-payment", json!({ "cardId": card, "month": next })).len(), 1, "nothing else that month");
    apply(&connection, "card-payment", None, json!({ "cardId": card }));
    let state = model::purchase_state_of(&connection, &purchase).unwrap().unwrap();
    assert_eq!((state.paid_count, state.remaining.as_str()), (2, "33333.33"));

    // It cannot shrink below what was paid; deleting it keeps the payments.
    let shrink = ops::apply(&connection, "manual", "card-purchase", Some(&purchase), "save", &values(json!({ "cardId": card, "name": "Heladera", "total": "100000", "installmentCount": 1 })));
    assert!(matches!(shrink, Err(OpError::Rejected { .. })));
    delete(&connection, "card-purchase", &purchase);
    assert_eq!(count(&connection, "SELECT COUNT(*) FROM finance_movements WHERE card_purchase_id IS NULL AND installment_number IS NOT NULL"), 2);
}

#[test]
fn a_purchase_creates_its_first_card_when_there_is_none() {
    let connection = database();
    let catalog = forms::catalog(&connection).unwrap();
    let form = forms::build(&connection, &catalog, "card-purchase", None, &Values::new()).unwrap().unwrap();
    assert_eq!(form.fields[0].key, "newCard");
    apply(&connection, "card-purchase", None, json!({ "newCard": "Master", "name": "Zapatillas", "total": "90000", "installmentCount": "3" }));
    assert_eq!(model::list_cards(&connection).unwrap()[0].name, "Master");
}

#[test]
fn a_loan_is_its_total_in_installments_paid_with_what_each_cost() {
    let connection = database();
    let month = current_month();
    // The total is what is paid in all, interest included: 3 installments of $ 200.000,01.
    let saved = apply(&connection, "loan", None, json!({ "name": "Préstamo banco", "amount": "600000.03", "installmentCount": 3, "firstMonth": month }));
    assert_eq!(saved.message, "Préstamo guardado: Préstamo banco · $ 600.000,03 en 3 cuotas de $ 200.000,01.");
    let loan = id(saved);
    let state = model::loan_state_of(&connection, &loan).unwrap().unwrap();
    let amounts = state.installments.iter().map(|installment| installment.amount.as_str()).collect::<Vec<_>>();
    assert_eq!(amounts, ["200000.01", "200000.01", "200000.01"]);

    // Before paying, the installment counts with its share in the Resumen and in Pagos.
    let view = screen::overview(&connection, &month).unwrap();
    let item = view.commitments.items.iter().find(|item| item.kind == "loan").unwrap();
    assert_eq!((item.amount.as_deref(), item.status), (Some("200000.01"), "pending"));
    assert_eq!(view.commitments.pending_note, None, "a loan installment has its amount");
    let payments = screen::payments(&connection, &month).unwrap();
    assert_eq!(payments.loans[0].installment_amount.as_deref(), Some("200000.01"));
    assert_eq!(payments.pending.iter().map(|money| money.amount.as_str()).collect::<Vec<_>>(), ["200000.01"]);

    // The form starts with it; what was really paid replaces it.
    let catalog = forms::catalog(&connection).unwrap();
    let form = forms::build(&connection, &catalog, "loan-payment", None, &Values::new()).unwrap().unwrap();
    let amount = form.fields.iter().find(|field| field.key == "amount").unwrap();
    assert_eq!(amount.value, json!("200000,01"), "as it is typed");
    assert_eq!(amount.help.as_deref(), Some("La cuota es de $ 200.000,01. Si pagaste otro importe, cambialo."));
    let first = apply(&connection, "loan-payment", None, json!({ "loanId": "prestamo banco", "amount": "200.000,50" }));
    assert_eq!(first.message, "Cuota 1/3 de Préstamo banco pagada: $ 200.000,50. Quedan 2.");
    let view = screen::overview(&connection, &month).unwrap();
    assert_eq!(view.commitments.items.iter().find(|item| item.kind == "loan").and_then(|item| item.amount.clone()), Some("200000.50".into()), "once paid, what it cost");

    // Without an amount (the assistant, when the person did not say it), its share.
    let second = apply(&connection, "loan-payment", None, json!({ "loanId": loan }));
    assert_eq!(second.message, "Cuota 2/3 de Préstamo banco pagada: $ 200.000,01. Quedan 1.");
    let state = model::loan_state_of(&connection, &loan).unwrap().unwrap();
    assert_eq!((state.paid_count, state.total_paid.as_str(), state.next_number), (2, "400000.51", Some(3)));
    assert_eq!(rejected(&connection, "loan-payment", json!({ "loanId": loan, "amount": "1", "number": 1 })), ["number"]);
    let last = apply(&connection, "loan-payment", None, json!({ "loanId": loan, "amount": "65000" }));
    assert!(last.message.ends_with("Con esta terminaste el préstamo."), "{}", last.message);
    let category: Option<String> = connection.query_row("SELECT category_id FROM finance_movements WHERE loan_id=?1 LIMIT 1", [&loan], |row| row.get(0)).unwrap();
    assert_eq!(category.as_deref(), Some("category-loans"));
}

#[test]
fn a_service_is_a_name_and_each_payment_says_what_it_cost() {
    let connection = database();
    let month = current_month();
    let catalog = forms::catalog(&connection).unwrap();
    let form = forms::build(&connection, &catalog, "service", None, &Values::new()).unwrap().unwrap();
    assert_eq!(form.fields.iter().map(|field| field.key.as_str()).collect::<Vec<_>>(), ["name"], "no amount to guess");

    // Even after its category was deleted.
    delete(&connection, "category", "category-services");
    let internet = id(apply(&connection, "service", None, json!({ "name": "Internet" })));

    // Before paying, it shows no amount: what is missing is not invented.
    let view = screen::overview(&connection, &month).unwrap();
    let pending = view.commitments.items.iter().find(|item| item.kind == "service").unwrap();
    assert_eq!((pending.status, pending.amount.as_deref()), ("pending", None));
    assert!(view.commitments.pending.is_empty());
    assert_eq!(view.commitments.pending_note.as_deref(), Some("1 servicio"));
    let payments = screen::payments(&connection, &month).unwrap();
    assert_eq!(payments.pending_note.as_deref(), Some("1 servicio"));

    // Paying asks what it cost this month.
    let catalog = forms::catalog(&connection).unwrap();
    let pay = forms::build(&connection, &catalog, "service-payment", None, &Values::new()).unwrap().unwrap();
    let amount = pay.fields.iter().find(|field| field.key == "amount").unwrap();
    assert_eq!((amount.value.clone(), amount.help.is_none()), (json!(""), true), "nothing typed for it");
    assert_eq!(rejected(&connection, "service-payment", json!({ "serviceId": "internet" })), ["amount"]);
    let paid = apply(&connection, "service-payment", None, json!({ "serviceId": "internet", "amount": "45.000" }));
    assert_eq!(paid.message, format!("Internet de {} pagado: $ 45.000.", crate::finance::month_label(&month)));
    assert_eq!(count(&connection, "SELECT COUNT(*) FROM finance_categories WHERE id='category-services' AND name='Servicios'"), 1);
    assert_eq!(rejected(&connection, "service-payment", json!({ "serviceId": internet, "amount": "1" })), ["month"], "one payment per month");

    // That amount is the one shown everywhere.
    let view = screen::overview(&connection, &month).unwrap();
    let done = view.commitments.items.iter().find(|item| item.kind == "service").unwrap();
    assert_eq!((done.status, done.amount.as_deref()), ("paid", Some("45000.00")));
    assert_eq!(view.commitments.pending_note, None);
    let payments = screen::payments(&connection, &month).unwrap();
    assert_eq!(payments.services[0].paid.as_ref().map(|paid| paid.amount.as_str()), Some("45000.00"));
    assert_eq!(payments.paid[0].amount, "45000.00");

    // The next month asks again; the last payment is only a reminder, with its currency.
    let next = add_months(&month, 1);
    apply(&connection, "movement", paid.saved_id.as_deref(), json!({ "amount": "46100" }));
    let catalog = forms::catalog(&connection).unwrap();
    let form = forms::build(&connection, &catalog, "service-payment", None, &values(json!({ "month": next }))).unwrap().unwrap();
    let amount = form.fields.iter().find(|field| field.key == "amount").unwrap();
    assert_eq!(amount.value, json!(""));
    assert_eq!(amount.help.as_deref(), Some("La vez anterior pagaste $ 46.100."));
    apply(&connection, "service-payment", None, json!({ "serviceId": internet, "month": next, "amount": "12", "currency": "USD" }));
    let catalog = forms::catalog(&connection).unwrap();
    let form = forms::build(&connection, &catalog, "service-payment", None, &Values::new()).unwrap().unwrap();
    assert_eq!(form.fields.iter().find(|field| field.key == "amount").and_then(|field| field.currency.as_ref()).map(|pick| pick.value.as_str()), Some("USD"));

    // A reload for another service forgets what was typed for this one.
    let reloaded = forms::build(&connection, &catalog, "service-payment", None, &values(json!({ "serviceId": internet, "amount": "999", "_changed": "serviceId" }))).unwrap().unwrap();
    assert_eq!(reloaded.fields.iter().find(|field| field.key == "amount").unwrap().value, json!(""));

    // It does not show before it existed.
    assert!(model::services_of_month(&connection, &add_months(&month, -1)).unwrap().is_empty());

    // Deleting the service keeps its payments.
    delete(&connection, "service", &internet);
    assert_eq!(count(&connection, "SELECT COUNT(*) FROM finance_movements WHERE category_id='category-services'"), 2);
}

#[test]
fn a_card_summary_has_its_taxes_paid_with_what_they_cost() {
    let connection = database();
    let month = current_month();
    let next = add_months(&month, 1);
    let visa = id(apply(&connection, "card", None, json!({ "name": "Visa" })));
    apply(&connection, "card-purchase", None, json!({ "cardId": "Visa", "name": "Heladera", "total": "90000", "installmentCount": "3", "categoryId": "Hogar", "firstMonth": month }));

    // A month with installments: the taxes show, without an amount until paid.
    let view = screen::payments(&connection, &month).unwrap();
    let taxes = view.cards[0].taxes.clone().expect("the summary's taxes");
    assert_eq!((taxes.paid, taxes.currency.as_str()), (None, "ARS"));
    assert_eq!(view.pending_note.as_deref(), Some("los impuestos de 1 tarjeta"));
    let overview = screen::overview(&connection, &month).unwrap();
    let item = overview.commitments.items.iter().find(|item| item.kind == "card-taxes").expect("in the month's payments");
    assert_eq!((item.title.as_str(), item.amount.as_deref(), item.status), ("Impuestos de Visa", None, "pending"));
    // A month without installments: nothing to pay, nothing shown.
    let later = add_months(&month, 5);
    assert!(screen::payments(&connection, &later).unwrap().cards[0].taxes.is_none());
    assert_eq!(rejected(&connection, "card-taxes", json!({ "cardId": "Visa", "month": later, "amount": "3500" })), ["month"]);

    // Paid with what they cost, as an expense of «Impuestos».
    assert_eq!(rejected(&connection, "card-taxes", json!({ "cardId": "Visa", "month": month })), ["amount"]);
    let paid = apply(&connection, "card-taxes", None, json!({ "cardId": "Visa", "month": month, "amount": "3.500" }));
    assert_eq!(paid.message, format!("Impuestos de Visa de {} pagados: $ 3.500.", crate::finance::month_label(&month)));
    let movement = model::load_movement(&connection, paid.saved_id.as_deref().unwrap()).unwrap().unwrap();
    assert_eq!((movement.name.as_str(), movement.category_id.as_deref(), movement.amount.as_str()), ("Impuestos de Visa", Some("category-taxes"), "3500.00"));
    assert_eq!(rejected(&connection, "card-taxes", json!({ "cardId": "Visa", "month": month, "amount": "100" })), ["month"], "once a month");
    let view = screen::payments(&connection, &month).unwrap();
    assert_eq!(view.cards[0].taxes.as_ref().and_then(|taxes| taxes.paid.as_ref()).map(|paid| paid.amount.as_str()), Some("3500.00"));
    assert_eq!(view.cards[0].total[0].amount, "33500.00", "the summary adds them");
    assert_eq!(view.pending_note, None);
    let rows = screen::overview(&connection, &month).unwrap().recent;
    assert_eq!(rows.iter().find(|row| row.name == "Impuestos de Visa").and_then(|row| row.detail.clone()), Some(format!("Visa · resumen de {}", crate::finance::month_label(&month))));
    // Its form says what it pays; undoing it leaves them to pay again.
    let catalog = forms::catalog(&connection).unwrap();
    let edit = forms::build(&connection, &catalog, "movement", paid.saved_id.as_deref(), &Values::new()).unwrap().unwrap();
    assert_eq!((edit.kind.as_str(), edit.title.as_str()), ("movement", "Pago"), "edited as a payment");
    assert!(edit.fields[0].value.as_str().unwrap_or_default().starts_with("Impuestos de Visa · resumen de"));
    delete(&connection, "movement", paid.saved_id.as_deref().unwrap());
    assert!(screen::payments(&connection, &month).unwrap().cards[0].taxes.as_ref().is_some_and(|taxes| taxes.paid.is_none()));

    // With the installments, in one payment: the card's form offers them while unpaid.
    let form = forms::build(&connection, &catalog, "card-payment", None, &values(json!({ "cardId": visa, "month": next }))).unwrap().unwrap();
    assert!(form.fields.iter().any(|field| field.key == "taxes" && !field.required), "optional");
    let both = apply(&connection, "card-payment", None, json!({ "cardId": "Visa", "month": next, "taxes": "2000" }));
    assert!(both.message.ends_with("Impuestos: $ 2.000."), "{}", both.message);
    let ids = both.undo.as_ref().and_then(|undo| undo.values.get("ids")).and_then(|ids| ids.as_array()).map(Vec::len);
    assert_eq!(ids, Some(2), "the month's installment and the taxes, undone together");
    let form = forms::build(&connection, &catalog, "card-payment", None, &values(json!({ "cardId": visa, "month": next }))).unwrap().unwrap();
    assert!(!form.fields.iter().any(|field| field.key == "taxes"), "paid already");
    // The taxes of a card are rejected in their field when the card's form sends them twice.
    apply(&connection, "card-purchase", None, json!({ "cardId": "Visa", "name": "Silla", "total": "1000", "installmentCount": "1", "firstMonth": next }));
    match ops::apply(&connection, "manual", "card-payment", None, "save", &values(json!({ "cardId": "Visa", "month": next, "taxes": "100" }))) {
        Err(OpError::Rejected { errors, .. }) => assert_eq!(errors.into_keys().collect::<Vec<_>>(), ["month"]),
        other => panic!("taxes paid twice: {other:?}"),
    }
}

#[test]
fn what_is_missing_names_services_and_card_taxes() {
    assert_eq!(screen::unknown_note(1, 0).as_deref(), Some("1 servicio"));
    assert_eq!(screen::unknown_note(2, 0).as_deref(), Some("2 servicios"));
    assert_eq!(screen::unknown_note(1, 2).as_deref(), Some("1 servicio y los impuestos de 2 tarjetas"));
    assert_eq!(screen::unknown_note(0, 0), None);
}

#[test]
fn there_are_no_accounts_only_income_and_expenses() {
    let connection = database();
    // A load an older app kept in its queue may still say an account: it is saved without it.
    let saved = apply(&connection, "expense", None, json!({ "name": "Nafta", "amount": "45000", "categoryId": "Transporte", "accountId": "banco" }));
    assert_eq!(saved.message, "Gasto guardado: Nafta · $ 45.000 · Transporte");
    match ops::apply(&connection, "manual", "account", None, "save", &values(json!({ "name": "Banco" }))) {
        Err(OpError::Rejected { message, .. }) => assert_eq!(message, "Esa operación de Finanzas no existe."),
        other => panic!("accounts are gone: {other:?}"),
    }
    let catalog = forms::catalog(&connection).unwrap();
    for kind in ["expense", "income", "salary", "service-payment", "card-payment", "loan-payment", "card-taxes"] {
        let form = forms::build(&connection, &catalog, kind, None, &Values::new()).unwrap().unwrap();
        assert!(form.fields.iter().all(|field| field.key != "accountId"), "{kind} asks for an account");
    }
    assert!(forms::build(&connection, &catalog, "account", None, &Values::new()).unwrap().is_none());
}

#[test]
fn categories_are_deleted_not_deactivated() {
    let connection = database();
    let fuel = id(apply(&connection, "category", None, json!({ "name": "Nafta" })));
    apply(&connection, "expense", None, json!({ "name": "YPF", "amount": "100", "categoryId": fuel }));
    assert_eq!(rejected(&connection, "category", json!({ "name": "nafta" })), ["name"], "no two with the same name");
    let deleted = delete(&connection, "category", &fuel);
    assert_eq!(deleted.message, "Categoría borrada. Sus 1 movimientos quedan sin categoría.");
    assert_eq!(count(&connection, "SELECT COUNT(*) FROM finance_movements WHERE category_id IS NULL"), 1);
    let view = screen::overview(&connection, &current_month()).unwrap();
    assert_eq!(view.categories[0].name, "Sin categoría");
}

#[test]
fn a_category_with_a_budget_is_not_deleted() {
    let connection = database();
    let fuel = id(apply(&connection, "category", None, json!({ "name": "Nafta" })));
    let budget = id(apply(&connection, "budget", None, json!({ "categoryId": fuel, "amount": "1000" })));
    let catalog = forms::catalog(&connection).unwrap();
    let form = forms::build(&connection, &catalog, "category", Some(&fuel), &Values::new()).unwrap().unwrap();
    assert!(form.delete.is_none(), "the form does not offer it");
    assert!(form.intro.as_deref().unwrap_or_default().contains("borrá primero el presupuesto"));
    match ops::apply(&connection, "manual", "category", Some(&fuel), "delete", &Values::new()) {
        Err(OpError::Rejected { message, .. }) => assert!(message.starts_with("Nafta tiene un presupuesto"), "{message}"),
        other => panic!("a budgeted category should stay: {other:?}"),
    }
    assert_eq!(count(&connection, "SELECT COUNT(*) FROM finance_categories WHERE name='Nafta'"), 1);
    delete(&connection, "budget", &budget);
    delete(&connection, "category", &fuel);
    assert_eq!(count(&connection, "SELECT COUNT(*) FROM finance_categories WHERE name='Nafta'"), 0);
}

#[test]
fn a_budget_is_one_per_category_and_currency() {
    let connection = database();
    let first = id(apply(&connection, "budget", None, json!({ "categoryId": "Supermercado", "amount": "100000" })));
    let again = id(apply(&connection, "budget", None, json!({ "categoryId": "Supermercado", "amount": "120000" })));
    assert_eq!(first, again, "it replaces the amount");
    apply(&connection, "expense", None, json!({ "name": "Coto", "amount": "100000", "categoryId": "Supermercado" }));
    let rows = crate::finance_budgets::budgets_of_month(&connection, &current_month()).unwrap();
    assert_eq!((rows[0].percent, rows[0].status, rows[0].warning_percent, rows[0].over_percent), (83.3, "near", 80, 100));
    let view = screen::overview(&connection, &current_month()).unwrap();
    assert_eq!(view.categories[0].budget.as_ref().map(|budget| budget.status), Some("near"));
    // Only categories that exist, and of expenses.
    assert_eq!(rejected(&connection, "budget", json!({ "categoryId": "Inventada", "amount": "1000" })), ["categoryId"]);
    assert_eq!(rejected(&connection, "budget", json!({ "categoryId": "Sueldo", "amount": "1000" })), ["categoryId"]);
}

#[test]
fn each_budget_has_its_lines_and_a_load_says_when_it_crosses_them() {
    let connection = database();
    let month = current_month();
    let saved = apply(&connection, "budget", None, json!({ "categoryId": "Supermercado", "amount": "100000", "warningPercent": "70", "overPercent": "90" }));
    assert_eq!(saved.message, "Presupuesto de Supermercado: $ 100.000 por mes, amarillo al llegar al 70 % y rojo al pasar el 90 %. Este mes llevás $ 0 (0 %).");
    let budget = id(saved);

    // Under the yellow line: nothing to say.
    assert!(apply(&connection, "expense", None, json!({ "name": "Coto", "amount": "50000", "categoryId": "Supermercado" })).budgets.is_empty());
    // Reaching it: said with the load.
    let yellow = apply(&connection, "expense", None, json!({ "name": "Día", "amount": "25000", "categoryId": "Supermercado" }));
    assert_eq!(yellow.budgets.len(), 1);
    assert_eq!((yellow.budgets[0].status.as_str(), yellow.budgets[0].month.as_str()), ("near", month.as_str()));
    let plain = |text: &str| text.replace('\u{a0}', " ");
    assert_eq!(plain(&yellow.budgets[0].text), "Ojo con Supermercado: llevás $ 75.000 de $ 100.000 (75 %).");
    // Another category says nothing of it.
    assert!(apply(&connection, "expense", None, json!({ "name": "Nafta", "amount": "90000", "categoryId": "Transporte" })).budgets.is_empty());
    // Past the red line, before the limit: as chosen.
    let red = apply(&connection, "expense", None, json!({ "name": "Carrefour", "amount": "20000", "categoryId": "Supermercado" }));
    assert_eq!(plain(&red.budgets[0].text), "Supermercado está en rojo: llevás $ 95.000 de $ 100.000 (95 %).");
    let carrefour = id(red);
    // Every new expense while it stays red says it again; taking one back does not.
    assert_eq!(apply(&connection, "expense", None, json!({ "name": "Chino", "amount": "10000", "categoryId": "Supermercado" })).budgets[0].status, "over");
    assert!(delete(&connection, "expense", &carrefour).budgets.is_empty());
    // A paid card installment counts as well, in the month it is paid.
    apply(&connection, "card", None, json!({ "name": "Visa" }));
    apply(&connection, "card-purchase", None, json!({ "cardId": "Visa", "name": "Freezer", "total": "60000", "installmentCount": "3", "categoryId": "Supermercado", "firstMonth": month }));
    let installment = apply(&connection, "card-payment", None, json!({ "cardId": "Visa", "month": month }));
    assert_eq!(plain(&installment.budgets[0].text), "Te pasaste del presupuesto de Supermercado: llevás $ 105.000 de $ 100.000 (105 %).");
    // An expense of another month names the month.
    let previous = add_months(&month, -1);
    let past = apply(&connection, "expense", None, json!({ "name": "Coto", "amount": "80000", "categoryId": "Supermercado", "date": format!("{previous}-10") }));
    assert!(past.budgets[0].text.contains(&format!(" en {}", crate::finance::month_label(&previous))), "{}", past.budgets[0].text);

    // The Resumen shows it while it stays so.
    let view = screen::overview(&connection, &month).unwrap();
    assert_eq!(view.budget_alerts.len(), 1);
    assert_eq!(view.budget_alerts[0].status, "over");

    // The lines are checked, and kept when not given.
    assert_eq!(rejected(&connection, "budget", json!({ "categoryId": "Supermercado", "amount": "100000", "warningPercent": "0" })), ["warningPercent"]);
    assert_eq!(rejected(&connection, "budget", json!({ "categoryId": "Supermercado", "amount": "100000", "overPercent": "1000" })), ["overPercent"]);
    assert_eq!(rejected(&connection, "budget", json!({ "categoryId": "Supermercado", "amount": "100000", "warningPercent": "95", "overPercent": "90" })), ["overPercent"]);
    let kept = apply(&connection, "budget", Some(&budget), json!({ "categoryId": "Supermercado", "amount": "200000" }));
    assert!(kept.message.contains("amarillo al llegar al 70 % y rojo al pasar el 90 %"), "{}", kept.message);
    assert!(kept.message.ends_with("Este mes llevás $ 105.000 (52,5 %)."), "{}", kept.message);

    // The form brings them, with 80 and 100 for a new budget.
    let catalog = forms::catalog(&connection).unwrap();
    let fresh = forms::build(&connection, &catalog, "budget", None, &Values::new()).unwrap().unwrap();
    let value = |form: &forms::EntryForm, key: &str| form.fields.iter().find(|field| field.key == key).map(|field| field.value.clone()).expect(key);
    assert_eq!((value(&fresh, "warningPercent"), value(&fresh, "overPercent")), (json!("80"), json!("100")));
    let stored = forms::build(&connection, &catalog, "budget", Some(&budget), &Values::new()).unwrap().unwrap();
    assert_eq!((value(&stored, "warningPercent"), value(&stored, "overPercent")), (json!("70"), json!("90")));
}

#[test]
fn savings_and_dollars_count_in_the_month() {
    let connection = database();
    let month = current_month();
    apply(&connection, "income", None, json!({ "name": "Venta", "amount": "500000" }));
    apply(&connection, "savings", None, json!({ "reserveId": "Ahorro en pesos", "type": "deposit", "amount": "100000" }));
    let bought = apply(&connection, "exchange", None, json!({ "type": "buy", "dollars": "100", "pesos": "120.000" }));
    assert_eq!(bought.message, "Compraste US$ 100 por $ 120.000 ($ 1.200 cada dólar).");
    assert_eq!(rejected(&connection, "savings", json!({ "reserveId": "reserve-pesos", "type": "withdrawal", "amount": "100001" })), ["amount"]);
    let view = screen::overview(&connection, &month).unwrap();
    let pesos = &view.balance[0];
    assert_eq!((pesos.saved.as_str(), pesos.left.as_str()), ("220000.00", "280000.00"));
    assert_eq!(view.savings.iter().map(|total| (total.currency.as_str(), total.balance.as_str())).collect::<Vec<_>>(), [("ARS", "100000.00"), ("USD", "100.00")]);
    let savings = screen::savings(&connection).unwrap();
    assert_eq!(savings.movements.iter().filter(|row| row.kind == "exchange").count(), 1);
    let catalog = forms::catalog(&connection).unwrap();
    let edit = forms::build(&connection, &catalog, "savings", Some(&savings.movements[0].id), &Values::new()).unwrap().unwrap();
    assert_eq!(edit.kind, "exchange", "an exchange opens its own form");
}

#[test]
fn the_overview_says_how_the_month_goes() {
    let connection = database();
    crate::finance::seed_demo_data(&connection).unwrap();
    let month = current_month();
    let view = screen::overview(&connection, &month).unwrap();
    let pesos = &view.balance[0];
    assert_eq!(pesos.currency, "ARS");
    assert_eq!(pesos.salary, "1500000.00");
    assert!(pesos.expenses_change.is_some(), "compared with the month before");
    assert!(view.pace.as_ref().is_some_and(|pace| pace.projected.is_some()));
    assert!(view.commitments.items.iter().any(|item| item.kind == "service" && item.status == "paid"));
    assert!(view.commitments.items.iter().any(|item| item.kind == "card" && item.status == "pending"), "the fridge's second installment is due");
    assert!(view.commitments.items.iter().any(|item| item.kind == "loan"));
    assert_eq!(view.history.len(), 6);
    assert_eq!(view.debts.summary.upcoming.len(), 3);
    assert!(!view.debts.cards.is_empty() && !view.debts.loans.is_empty());
    assert!(!view.empty);
    let movements = screen::movements_view(&connection, &month, &screen::MovementFilter { search: "demo".into(), ..Default::default() }).unwrap();
    assert!(!movements.rows.is_empty());
    let history = screen::search(&connection, &screen::MovementFilter { search: "Supermercado".into(), ..Default::default() }, 0).unwrap();
    assert_eq!(history.count, 2, "both months");
    let sections = crate::finance_entry::manage_sections(&connection).unwrap();
    assert_eq!(sections.iter().map(|section| section.key).collect::<Vec<_>>(), [
        "cards",
        "purchases",
        "services",
        "loans",
        "budgets",
        "expense-categories",
        "income-categories",
        "reserves"
    ]);
}

#[test]
fn every_form_builds_and_its_kind_saves() {
    let connection = database();
    crate::finance::seed_demo_data(&connection).unwrap();
    let catalog = forms::catalog(&connection).unwrap();
    for group in forms::menu() {
        for item in group.items {
            let form = forms::build(&connection, &catalog, item.kind, None, &Values::new()).unwrap().unwrap_or_else(|| panic!("{}", item.kind));
            assert_eq!(form.kind, item.kind);
            assert!(form.fields.iter().all(|field| !field.key.is_empty()), "{}", item.kind);
            assert!(form.delete.is_none(), "a new {} cannot be deleted", item.kind);
        }
    }
    let form = forms::build(&connection, &catalog, "card-payment", None, &Values::new()).unwrap().unwrap();
    let checks = form.fields.iter().find(|field| field.key == "installments").unwrap();
    assert_eq!(checks.kind, "checks");
    assert_eq!(checks.value.as_array().map(Vec::len), Some(checks.options.len()), "all chosen at first");
    let payment = model::list_purchases(&connection).unwrap();
    assert!(!payment.is_empty());
    // A payment opens its own form, which undoes it.
    let form = forms::build(&connection, &catalog, "movement", Some("dev-move-fridge-1"), &Values::new()).unwrap().unwrap();
    assert_eq!(form.kind, "movement");
    assert_eq!(form.delete.as_ref().map(|delete| delete.label.as_str()), Some("Deshacer el pago"));
    assert_eq!(form.fields.iter().find(|field| field.key == "amount").unwrap().value, json!("60000"));
}

/// A library on disk with the app around it, as the commands see it.
fn library() -> (crate::host::AppHandle, crate::finance::FinanceContext, std::path::PathBuf) {
    let root = std::env::temp_dir().join(format!("notia-finance-{}", uuid::Uuid::new_v4()));
    std::fs::create_dir_all(root.join(".notia")).expect("library");
    let app = crate::create_app(crate::host::AppPaths::new(Some(root.join("app")), None), crate::host::HostPorts::default());
    let context = crate::finance::FinanceContext {
        library_path: root.display().to_string(),
        android_directory_uri: None,
        actor_library_user_id: "user-owner".into(),
        source: "android".into(),
    };
    (app, context, root)
}

#[test]
fn the_queue_of_the_app_cannot_duplicate_a_load() {
    use crate::finance_entry::{finance_apply, finance_form, ApplyPayload, FormPayload};
    let (app, context, root) = library();
    let apply = |value: Value, request: Option<&str>| {
        finance_apply(
            app.clone(),
            ApplyPayload {
                context: context.clone(),
                kind: "expense".into(),
                id: None,
                action: None,
                values: values(value),
                request_id: request.map(str::to_string),
            },
        )
        .expect("apply")
    };
    let first = apply(json!({ "name": "Nafta", "amount": "45000", "categoryId": "Transporte" }), Some("pedido-1"));
    assert!(first.ok && !first.duplicate, "{first:?}");
    let again = apply(json!({ "name": "Nafta", "amount": "45000", "categoryId": "Transporte" }), Some("pedido-1"));
    assert!(again.ok && again.duplicate);
    assert_eq!(again.saved_id, first.saved_id);

    // A rejection writes nothing and its id can be sent again once fixed.
    let wrong = apply(json!({ "name": "Kiosco", "amount": "abc", "categoryId": "Otros" }), Some("pedido-2"));
    assert!(!wrong.ok && wrong.errors.contains_key("amount"), "{wrong:?}");
    let fixed = apply(json!({ "name": "Kiosco", "amount": "1500", "categoryId": "Otros" }), Some("pedido-2"));
    assert!(fixed.ok && !fixed.duplicate);
    let connection = crate::finance::validate_context(&context, &app).expect("connection");
    assert_eq!(count(&connection, "SELECT COUNT(*) FROM finance_movements"), 2);
    assert_eq!(count(&connection, "SELECT COUNT(*) FROM finance_movements WHERE source='android'"), 2, "the app keeps its origin");

    // A form edits what was saved.
    let form = finance_form(app.clone(), FormPayload { context: context.clone(), kind: "movement".into(), id: first.saved_id.clone(), prefill: Values::new() }).expect("form");
    assert_eq!((form.kind.as_str(), form.fields[0].value.clone()), ("expense", json!("Nafta")));
    let gone = finance_form(app.clone(), FormPayload { context: context.clone(), kind: "movement".into(), id: Some("nope".into()), prefill: Values::new() });
    assert!(gone.is_err_and(|error| error.code == "notFound"));
    drop(connection);
    let _ = std::fs::remove_dir_all(root);
}

fn amounts(list: &[screen::Money]) -> Vec<(&str, &str)> {
    list.iter().map(|money| (money.currency.as_str(), money.amount.as_str())).collect()
}

#[test]
fn later_months_are_projected_with_each_installment_in_its_month() {
    let connection = database();
    let month = current_month();
    let (previous, next, after) = (add_months(&month, -1), add_months(&month, 1), add_months(&month, 2));
    let card = id(apply(&connection, "card", None, json!({ "name": "Visa" })));
    // Heladera: last month, this one and the next. Silla: the next two.
    let fridge = id(apply(&connection, "card-purchase", None, json!({ "cardId": card, "name": "Heladera", "total": "90000", "installmentCount": 3, "categoryId": "Hogar", "firstMonth": previous })));
    apply(&connection, "card-purchase", None, json!({ "cardId": card, "name": "Silla", "total": "40000", "installmentCount": 2, "categoryId": "Hogar", "firstMonth": next }));
    // A loan of 4 installments of $ 30.000, from last month.
    apply(&connection, "loan", None, json!({ "name": "Banco", "amount": "120000", "installmentCount": 4, "firstMonth": previous }));

    // This month: what is due and what is late, the loan's late one included.
    let now = screen::payments(&connection, &month).unwrap();
    assert!(!now.nav.projected);
    assert_eq!(now.cards[0].installments.iter().map(|installment| (installment.number, installment.late)).collect::<Vec<_>>(), [(1, true), (2, false)]);
    assert_eq!((now.loans[0].number, now.loans[0].late_count, now.loans[0].late_amount.as_deref()), (Some(2), 1, Some("30000.00")));
    assert_eq!(amounts(&now.pending), [("ARS", "120000.00")], "2 card installments and 2 loan installments");
    let overview = screen::overview(&connection, &month).unwrap();
    let loan = overview.commitments.items.iter().find(|item| item.kind == "loan").unwrap();
    assert_eq!((loan.subtitle.as_str(), loan.amount.as_deref(), loan.status), ("Cuota 2 de 4 · 1 atrasada", Some("60000.00"), "late"));
    assert_eq!(amounts(&overview.commitments.pending), [("ARS", "120000.00")]);
    // What is owed in all, and when it ends.
    let debts = &overview.debts;
    assert_eq!((debts.loans[0].remaining.as_str(), debts.loans[0].installments_left), ("120000.00", 4));
    assert_eq!(amounts(&debts.summary.remaining), [("ARS", "250000.00")]);
    assert_eq!(debts.summary.last_month, Some(crate::finance::month_label(&after)), "the chair's last installment and the loan's");
    // Cards and loans apart, and both together: what the month asks (the
    // late ones included), what is left and what comes next.
    let pesos = |list: &[screen::MonthDue]| list.iter().map(|due| due.amounts.iter().map(|money| money.amount.clone()).collect::<Vec<_>>().join("+")).collect::<Vec<_>>();
    let month_of = |summary: &screen::DebtSummary| (pesos_of(&summary.month_total), pesos_of(&summary.month_paid), pesos_of(&summary.month_pending));
    assert_eq!(month_of(&debts.card_summary), ("60000.00".into(), String::new(), "60000.00".into()), "the late one and this month's");
    assert_eq!(amounts(&debts.card_summary.remaining), [("ARS", "130000.00")]);
    assert_eq!(pesos(&debts.card_summary.upcoming), ["50000.00", "20000.00", ""], "the fridge and the chair, then the chair");
    assert_eq!(month_of(&debts.loan_summary), ("60000.00".into(), String::new(), "60000.00".into()));
    assert_eq!(amounts(&debts.loan_summary.remaining), [("ARS", "120000.00")]);
    assert_eq!(pesos(&debts.loan_summary.upcoming), ["30000.00", "30000.00", ""]);
    assert_eq!(pesos(&debts.summary.upcoming), ["80000.00", "50000.00", ""]);
    assert_eq!(debts.summary.month_total, overview.commitments.pending, "what is left to pay of cards and loans");
    assert_eq!(debts.card_summary.last_month, Some(crate::finance::month_label(&after)));

    // The next month is a projection: what is before it is paid in its month.
    let projected = screen::payments(&connection, &next).unwrap();
    assert!(projected.nav.projected);
    let visa = &projected.cards[0];
    assert_eq!(visa.installments.iter().map(|installment| (installment.name.as_str(), installment.number, installment.late)).collect::<Vec<_>>(), [("Heladera", 3, false), ("Silla", 1, false)]);
    assert_eq!((amounts(&visa.total), amounts(&visa.debt)), (vec![("ARS", "50000.00")], vec![("ARS", "70000.00")]));
    let row = visa.purchases.iter().find(|row| row.id == fridge).unwrap();
    assert_eq!((row.paid_count, row.remaining.as_str(), row.finished), (2, "30000.00", false));
    assert_eq!((projected.loans[0].number, projected.loans[0].late_count, projected.loans[0].paid_count), (Some(3), 0, 2));
    assert_eq!(amounts(&projected.pending), [("ARS", "80000.00")], "what the month before said comes next");
    let projected = screen::overview(&connection, &next).unwrap();
    assert!(projected.commitments.items.iter().all(|item| item.status != "late"));
    assert_eq!(amounts(&projected.commitments.pending), [("ARS", "80000.00")]);
    assert_eq!(amounts(&projected.debts.summary.remaining), [("ARS", "130000.00")], "from that month on");
    // What it asks of each is what the month before announced for it; nothing is paid yet.
    for (now, then) in [(&debts.card_summary, &projected.debts.card_summary), (&debts.loan_summary, &projected.debts.loan_summary), (&debts.summary, &projected.debts.summary)] {
        assert_eq!(then.month_total, now.upcoming[0].amounts);
        assert!(then.month_paid.is_empty());
    }

    // After the last installment, nothing is owed.
    let free = add_months(&month, 3);
    let clear = screen::payments(&connection, &free).unwrap();
    assert!(clear.pending.is_empty() && clear.loans.is_empty() && clear.cards[0].installments.is_empty());
    let overview = screen::overview(&connection, &free).unwrap();
    assert!(overview.debts.summary.remaining.is_empty() && overview.debts.summary.last_month.is_none() && overview.debts.summary.month_total.is_empty());

    // Paying a later month pays only its installments; this month keeps its own.
    let catalog = forms::catalog(&connection).unwrap();
    let form = forms::build(&connection, &catalog, "card-payment", None, &values(json!({ "cardId": card, "month": next }))).unwrap().unwrap();
    let options = form.fields.iter().find(|field| field.key == "installments").map(|field| field.options.len());
    assert_eq!(options, Some(2));
    apply(&connection, "card-payment", None, json!({ "cardId": card, "month": next }));
    let now = screen::payments(&connection, &month).unwrap();
    assert_eq!(now.cards[0].pending_count, 2, "the late one and this month's");
    // Paying the loan pays the late installment first.
    apply(&connection, "loan-payment", None, json!({ "loanId": "banco", "amount": "31000" }));
    let now = screen::payments(&connection, &month).unwrap();
    assert_eq!((now.loans[0].late_count, now.loans[0].late_amount.as_deref()), (0, None));
    // What was paid counts on its side, with what it cost: the late one paid
    // this month is paid this month; what was paid for the next one is not.
    let debts = screen::overview(&connection, &month).unwrap().debts;
    assert_eq!(month_of(&debts.card_summary), ("60000.00".into(), String::new(), "60000.00".into()));
    assert_eq!(amounts(&debts.card_summary.remaining), [("ARS", "80000.00")]);
    assert_eq!(month_of(&debts.loan_summary), ("61000.00".into(), "31000.00".into(), "30000.00".into()));
    assert_eq!(amounts(&debts.loan_summary.remaining), [("ARS", "90000.00")]);
    assert_eq!(month_of(&debts.summary), ("121000.00".into(), "31000.00".into(), "90000.00".into()));
    assert_eq!(amounts(&debts.summary.remaining), [("ARS", "170000.00")]);
    // The next month: the card's installments are paid ahead.
    let then = screen::overview(&connection, &next).unwrap().debts;
    assert_eq!(month_of(&then.card_summary), ("50000.00".into(), "50000.00".into(), String::new()));
}

fn pesos_of(list: &[screen::Money]) -> String {
    list.iter().map(|money| money.amount.as_str()).collect::<Vec<_>>().join("+")
}

#[test]
fn projected_months_estimate_services_and_card_taxes_with_the_last_payment() {
    let connection = database();
    let month = current_month();
    let (previous, next, after) = (add_months(&month, -1), add_months(&month, 1), add_months(&month, 2));
    for name in ["Internet", "Luz", "Gas"] {
        apply(&connection, "service", None, json!({ "name": name }));
    }
    connection.execute("UPDATE finance_services SET created_at='0'", []).unwrap();
    // Internet, paid last month and this one; Luz, only last month; Gas, never.
    apply(&connection, "service-payment", None, json!({ "serviceId": "internet", "month": previous, "amount": "40000" }));
    apply(&connection, "service-payment", None, json!({ "serviceId": "internet", "month": month, "amount": "50000" }));
    apply(&connection, "service-payment", None, json!({ "serviceId": "luz", "month": previous, "amount": "20000" }));
    // A card with a purchase in 3 installments and this month's taxes paid.
    apply(&connection, "card", None, json!({ "name": "Visa" }));
    apply(&connection, "card-purchase", None, json!({ "cardId": "Visa", "name": "Heladera", "total": "90000", "installmentCount": 3, "categoryId": "Hogar", "firstMonth": month }));
    apply(&connection, "card-taxes", None, json!({ "cardId": "Visa", "month": month, "amount": "3500" }));

    // This month: what is not paid has no amount.
    let now = screen::payments(&connection, &month).unwrap();
    assert!(now.pending_estimated.is_empty() && now.services.iter().all(|service| service.estimate.is_none()));
    assert_eq!(now.pending_note.as_deref(), Some("2 servicios"));
    assert_eq!(now.pending, now.pending_installments);

    // The next month: each one as its last payment, this month's if it has one.
    let then = screen::payments(&connection, &next).unwrap();
    let estimate = |name: &str| then.services.iter().find(|service| service.name == name).unwrap().estimate.as_ref().map(|estimate| (estimate.amount.clone(), estimate.month.clone()));
    assert_eq!(estimate("Internet"), Some(("50000.00".to_string(), month.clone())));
    assert_eq!(estimate("Luz"), Some(("20000.00".to_string(), previous.clone())), "not paid this month: the one before");
    assert_eq!(estimate("Gas"), None, "never paid: nothing to repeat");
    assert_eq!(then.cards[0].taxes_estimate.as_ref().map(|estimate| estimate.amount.as_str()), Some("3500.00"));
    assert_eq!((pesos_of(&then.pending_installments), pesos_of(&then.pending_estimated), pesos_of(&then.pending)), ("30000.00".into(), "73500.00".into(), "103500.00".into()));
    assert_eq!(then.pending_note.as_deref(), Some("1 servicio sin estimar"));
    // The month's payments in the summary say the same.
    let overview = screen::overview(&connection, &next).unwrap();
    assert_eq!(overview.commitments.pending, then.pending);
    assert_eq!(overview.commitments.pending_estimated, then.pending_estimated);
    let internet = overview.commitments.items.iter().find(|item| item.title == "Internet").unwrap();
    assert_eq!((internet.amount.as_deref(), internet.estimated, internet.status), (Some("50000.00"), true, "pending"));
    assert_eq!(internet.subtitle, format!("Estimado con el pago de {}", crate::finance::month_label(&month)));
    let taxes = overview.commitments.items.iter().find(|item| item.kind == "card-taxes").unwrap();
    assert_eq!((taxes.amount.as_deref(), taxes.estimated), (Some("3500.00"), true));
    // The debts are only installments: the estimates do not owe anything.
    assert_eq!(pesos_of(&overview.debts.summary.month_total), "30000.00");

    // A payment made ahead is paid in its month and is not an estimate for the others.
    apply(&connection, "service-payment", None, json!({ "serviceId": "luz", "month": next, "amount": "99000" }));
    let then = screen::payments(&connection, &next).unwrap();
    let luz = then.services.iter().find(|service| service.name == "Luz").unwrap();
    assert!(luz.paid.is_some() && luz.estimate.is_none());
    let later = screen::payments(&connection, &after).unwrap();
    let luz = later.services.iter().find(|service| service.name == "Luz").unwrap();
    assert_eq!(luz.estimate.as_ref().map(|estimate| estimate.amount.as_str()), Some("20000.00"));
}


#[test]
fn metrics_show_what_was_paid_and_what_comes_by_kind() {
    use crate::finance_metrics::{metrics, ExpenseKind};
    let connection = database();
    let month = current_month();
    let day = |month: &str| format!("{month}-10");
    let (one, two) = (add_months(&month, -1), add_months(&month, -2));
    // Two months ago and last month: groceries and the internet.
    apply(&connection, "expense", None, json!({ "name": "Super", "amount": "60000", "categoryId": "Otros", "date": day(&two) }));
    apply(&connection, "expense", None, json!({ "name": "Super", "amount": "30000", "categoryId": "Otros", "date": day(&one) }));
    apply(&connection, "service", None, json!({ "name": "Internet" }));
    connection.execute("UPDATE finance_services SET created_at='0'", []).unwrap();
    apply(&connection, "service-payment", None, json!({ "serviceId": "internet", "month": two, "amount": "40000", "date": day(&two) }));
    apply(&connection, "service-payment", None, json!({ "serviceId": "internet", "month": one, "amount": "50000", "date": day(&one) }));
    // From this month: a purchase in 3 installments and a loan in 4.
    apply(&connection, "card", None, json!({ "name": "Visa" }));
    apply(&connection, "card-purchase", None, json!({ "cardId": "Visa", "name": "Heladera", "total": "90000", "installmentCount": 3, "categoryId": "Hogar", "firstMonth": month }));
    apply(&connection, "loan", None, json!({ "name": "Banco", "amount": "120000", "installmentCount": 4, "firstMonth": month }));

    let view = metrics(&connection, &month).unwrap();
    assert_eq!(view.months.len(), 9, "five months back, this one and three ahead");
    let at = |month: &str| view.months.iter().find(|row| row.month == month).unwrap();
    let value = |month: &str, kind: ExpenseKind| {
        let value = at(month).values.iter().find(|value| value.key == kind).unwrap();
        (value.paid.clone(), value.expected.clone(), value.estimated)
    };
    let pair = |paid: &str, expected: &str, estimated: bool| (paid.to_string(), expected.to_string(), estimated);

    // What was paid, by kind and by the day it was paid.
    assert_eq!(value(&one, ExpenseKind::Services), pair("50000.00", "0.00", false));
    assert_eq!(value(&one, ExpenseKind::Other), pair("30000.00", "0.00", false));
    assert_eq!(at(&two).total, "100000.00");
    assert!(!at(&one).current && !at(&one).projected);

    // This month: the installments due, and what the averages say.
    assert!(at(&month).current);
    assert_eq!(value(&month, ExpenseKind::Cards), pair("0.00", "30000.00", false));
    assert_eq!(value(&month, ExpenseKind::Loans), pair("0.00", "30000.00", false));
    assert_eq!(value(&month, ExpenseKind::Services), pair("0.00", "50000.00", true), "its last payment");
    assert_eq!(value(&month, ExpenseKind::Other), pair("0.00", "45000.00", true), "the average of the complete months with expenses");
    assert_eq!(value(&month, ExpenseKind::CardTaxes), pair("0.00", "0.00", false), "never paid: no estimate");

    // Later months: each installment in its month, until they end.
    let next = add_months(&month, 1);
    assert!(at(&next).projected && at(&next).estimated);
    assert_eq!(at(&next).total, "155000.00");
    let last = add_months(&month, 3);
    assert_eq!(value(&last, ExpenseKind::Cards), pair("0.00", "0.00", false), "the purchase ended");
    assert_eq!(value(&last, ExpenseKind::Loans), pair("0.00", "30000.00", false));

    // In short, by kind.
    let cards = view.kinds.iter().find(|kind| kind.key == ExpenseKind::Cards).unwrap();
    assert_eq!((cards.label, cards.next.as_str(), cards.next_estimated), ("Tarjetas", "30000.00", false));
    let services = view.kinds.iter().find(|kind| kind.key == ExpenseKind::Services).unwrap();
    assert_eq!((services.average.as_str(), services.next.as_str(), services.next_estimated), ("45000.00", "50000.00", true));
    assert_eq!((view.next.as_str(), view.next_estimated), ("155000.00", true));

    // Paying this month's installment moves it from expected to paid.
    apply(&connection, "card-payment", None, json!({ "cardId": "Visa" }));
    let view = metrics(&connection, &month).unwrap();
    let cards = view.months.iter().find(|row| row.month == month).unwrap().values.iter().find(|value| value.key == ExpenseKind::Cards).unwrap().clone();
    assert_eq!((cards.paid.as_str(), cards.expected.as_str()), ("30000.00", "0.00"));
}

#[test]
fn the_android_session_says_its_version_and_comes_back_as_the_context() {
    use crate::finance::FinanceContext;
    use crate::finance_entry::{FinanceSession, FINANCE_API_VERSION};

    let context = FinanceContext { library_path: "/datos/Casa".into(), android_directory_uri: None, actor_library_user_id: "user-owner".into(), source: "android".into() };
    let session = serde_json::to_value(FinanceSession { context, api_version: FINANCE_API_VERSION }).unwrap();
    assert_eq!(session["apiVersion"], json!(FINANCE_API_VERSION), "next to the context, not inside another object");
    assert_eq!(session["libraryPath"], json!("/datos/Casa"));

    // The app sends it back as the context of every command, with its own `libraryId`.
    let mut sent = session.clone();
    sent["libraryId"] = json!("library-1");
    let back: FinanceContext = serde_json::from_value(sent).expect("the extra fields are ignored");
    assert_eq!((back.library_path.as_str(), back.source.as_str()), ("/datos/Casa", "android"));
}
