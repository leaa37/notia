// What the tests of the screen get from Rust.
import type { ManageSection } from '../types/financeEntry'
import type { FinanceMetrics, FinanceMovements, FinanceOverview, FinancePayments, FinanceSavings, MetricsMonth } from '../types/financeScreen'

const nav = { month: '2026-11', label: 'noviembre 2026', previous: '2026-10', next: '2026-12', isCurrent: true, projected: false }
const pesos = (amount: string) => ({ currency: 'ARS', amount })

export const overview: FinanceOverview = {
  ...nav,
  balance: [{ currency: 'ARS', income: '1500000.00', salary: '1500000.00', otherIncome: '0.00', expenses: '400000.00', saved: '100000.00', left: '1000000.00', spentPercent: 26.7, savedPercent: 6.7, previousExpenses: '500000.00', expensesChange: -20 }],
  pace: { daysElapsed: 20, daysInMonth: 30, dailyAverage: '20000.00', projected: '600000.00', expenseCount: 12, biggest: null },
  commitments: {
    items: [
      { kind: 'service', id: 's1', title: 'Internet', subtitle: 'Sin pagar', amount: null, currency: 'ARS', status: 'pending', estimated: false },
      { kind: 'card', id: 'c1', title: 'Visa', subtitle: '2 cuotas', amount: '90000.00', currency: 'ARS', status: 'late', estimated: false },
      { kind: 'loan', id: 'l1', title: 'Préstamo', subtitle: 'Cuota 2 de 12', amount: '62000.00', currency: 'ARS', status: 'paid', estimated: false },
    ],
    paid: [pesos('62000.00')],
    pending: [pesos('90000.00')],
    pendingInstallments: [pesos('90000.00')],
    pendingEstimated: [],
    pendingNote: '1 servicio',
    paidCount: 1,
    pendingCount: 2,
  },
  categories: [{ categoryId: 'category-supermarket', name: 'Supermercado', currency: 'ARS', amount: '280000.00', percent: 70, count: 4, budget: { id: 'b1', categoryId: 'category-supermarket', categoryName: 'Supermercado', currency: 'ARS', budget: '250000.00', spent: '280000.00', remaining: '-30000.00', percent: 112, warningPercent: 80, overPercent: 100, status: 'over' } }],
  budgetAlerts: [{ budgetId: 'b1', category: 'Supermercado', month: '2026-11', status: 'over', text: 'Te pasaste del presupuesto de Supermercado: llevás $ 280.000 de $ 250.000 (112 %).' }],
  history: ['06', '07', '08', '09', '10', '11'].map((month) => ({ month: `2026-${month}`, label: `${month}`, income: '1500000.00', expenses: '400000.00', saved: '0.00' })),
  debts: {
    cards: [{ id: 'c1', name: 'Visa', remaining: [pesos('540000.00')], installmentsLeft: 9, lastMonth: 'agosto 2027' }],
    cardSummary: { monthTotal: [pesos('90000.00')], monthPaid: [pesos('30000.00')], monthPending: [pesos('60000.00')], remaining: [pesos('540000.00')], upcoming: [], lastMonth: 'agosto 2027' },
    loans: [],
    loanSummary: { monthTotal: [], monthPaid: [], monthPending: [], remaining: [], upcoming: [], lastMonth: null },
    summary: { monthTotal: [pesos('90000.00')], monthPaid: [pesos('30000.00')], monthPending: [pesos('60000.00')], remaining: [pesos('540000.00')], upcoming: [], lastMonth: 'agosto 2027' },
  },
  savings: [{ currency: 'ARS', balance: '300000.00', savedThisMonth: '100000.00' }],
  topExpenses: [{ id: 'm1', kind: 'expense', name: 'Coto', categoryId: 'category-supermarket', category: 'Supermercado', amount: '90000.00', currency: 'ARS', date: '2026-11-05', detail: null, tag: null }],
  recent: [],
  empty: false,
}

export const payments: FinancePayments = {
  ...nav,
  services: [{ id: 's1', name: 'Internet', paid: null, currency: null, estimate: null }],
  cards: [{
    id: 'c1',
    name: 'Visa',
    installments: [
      { purchaseId: 'p1', name: 'Heladera', number: 3, count: 12, month: '2026-11', amount: '60000.00', currency: 'ARS', paid: null, late: false },
      { purchaseId: 'p2', name: 'Zapatillas', number: 1, count: 3, month: '2026-10', amount: '30000.00', currency: 'ARS', paid: null, late: true },
    ],
    total: [pesos('90000.00')],
    pending: [pesos('90000.00')],
    pendingCount: 2,
    debt: [pesos('600000.00')],
    purchases: [{ id: 'p1', name: 'Heladera', category: 'Hogar', total: '720000.00', currency: 'ARS', count: 12, paidCount: 2, remaining: '600000.00', firstMonth: '2026-09', lastMonth: '2027-08', finished: false }],
    taxes: { paid: null, currency: 'ARS' },
    taxesEstimate: null,
  }],
  loans: [{ id: 'l1', name: 'Préstamo', currency: 'ARS', amount: '744000.00', count: 12, number: 2, installmentAmount: '62000.00', paid: null, nextNumber: 2, paidCount: 1, totalPaid: '62000.00', lateCount: 0, lateAmount: null, finished: false }],
  paid: [],
  pending: [pesos('152000.00')],
  pendingInstallments: [pesos('152000.00')],
  pendingEstimated: [],
  pendingNote: '1 servicio y los impuestos de 1 tarjeta',
}

/** December, from November: the installments, and the service and the taxes estimated with their last payment. */
export const projectedPayments: FinancePayments = {
  ...payments,
  month: '2026-12',
  label: 'diciembre 2026',
  isCurrent: false,
  projected: true,
  services: [{ id: 's1', name: 'Internet', paid: null, currency: null, estimate: { amount: '45000.00', currency: 'ARS', month: '2026-11' } }],
  cards: [{ ...payments.cards[0], installments: [payments.cards[0].installments[0]], total: [pesos('60000.00')], pending: [pesos('60000.00')], pendingCount: 1, taxesEstimate: { amount: '3500.00', currency: 'ARS', month: '2026-11' } }],
  pending: [pesos('170500.00')],
  pendingInstallments: [pesos('122000.00')],
  pendingEstimated: [pesos('48500.00')],
  pendingNote: null,
}

export const movements: FinanceMovements = {
  ...nav,
  rows: overview.topExpenses,
  income: [],
  expenses: [pesos('90000.00')],
  categories: [{ id: 'category-supermarket', name: 'Supermercado' }],
}

export const savings: FinanceSavings = {
  reserves: [{ id: 'reserve-pesos', name: 'Ahorro en pesos', currency: 'ARS', balance: '300000.00', goal: '1000000.00', goalPercent: 30, savedThisMonth: '100000.00' }],
  totals: [{ currency: 'ARS', balance: '300000.00', savedThisMonth: '100000.00' }],
  dollarsInPesos: null,
  movements: [],
  quotes: [],
  quotesError: 'sin red',
}

export const manage: ManageSection[] = [
  { key: 'cards', title: 'Tarjetas', addKind: 'card', addLabel: 'Nueva tarjeta', empty: 'Sin tarjetas.', rows: [{ id: 'c1', kind: 'card', title: 'Visa', subtitle: '1 compra en curso', muted: false }] },
  { key: 'expense-categories', title: 'Categorías de gastos', addKind: 'category', addLabel: 'Nueva categoría', empty: 'Sin categorías.', rows: [{ id: 'category-supermarket', kind: 'category', title: 'Supermercado', subtitle: '4 movimientos', muted: false }] },
]

const metricsMonth = (month: string, label: string, longLabel: string, offset: number, cards: [string, string], services: [string, string, boolean]): MetricsMonth => ({
  month,
  label,
  longLabel,
  current: offset === 0,
  projected: offset > 0,
  values: [
    { key: 'cards', paid: cards[0], expected: cards[1], estimated: false },
    { key: 'services', paid: services[0], expected: services[1], estimated: services[2] },
  ],
  paid: String(Number(cards[0]) + Number(services[0])),
  expected: String(Number(cards[1]) + Number(services[1])),
  total: String(Number(cards[0]) + Number(cards[1]) + Number(services[0]) + Number(services[1])),
  estimated: services[2],
})

export const metrics: FinanceMetrics = {
  currentMonth: '2026-11',
  series: [{ key: 'cards', label: 'Tarjetas' }, { key: 'services', label: 'Servicios' }],
  months: [
    metricsMonth('2026-10', 'oct 26', 'octubre 2026', -1, ['90000.00', '0.00'], ['45000.00', '0.00', false]),
    metricsMonth('2026-11', 'nov 26', 'noviembre 2026', 0, ['30000.00', '60000.00'], ['0.00', '45000.00', true]),
    metricsMonth('2026-12', 'dic 26', 'diciembre 2026', 1, ['0.00', '90000.00'], ['0.00', '45000.00', true]),
  ],
  kinds: [
    { key: 'cards', label: 'Tarjetas', average: '90000.00', next: '90000.00', nextEstimated: false },
    { key: 'services', label: 'Servicios', average: '45000.00', next: '45000.00', nextEstimated: true },
  ],
  average: '135000.00',
  next: '135000.00',
  nextEstimated: true,
  notes: ['En pesos: lo que está en dólares no entra.'],
}
