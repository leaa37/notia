// What the tabs of Finanzas show, as `finance_screen.rs` builds it. Every
// figure comes from Rust; the screen only draws it.

export interface Money {
  currency: string
  amount: string
}

export interface MonthNav {
  month: string
  label: string
  previous: string
  next: string
  isCurrent: boolean
  /** A month after the current one: it assumes each earlier installment is paid in its month. */
  projected: boolean
}

export interface MovementRow {
  id: string
  kind: 'expense' | 'income'
  name: string
  categoryId: string | null
  category: string | null
  amount: string
  currency: string
  date: string
  /** What it pays: «Cuota 3/12 · Visa», «Servicio de noviembre 2026». */
  detail: string | null
  tag: 'card' | 'loan' | 'service' | 'salary' | null
}

export interface Balance {
  currency: string
  income: string
  salary: string
  otherIncome: string
  expenses: string
  saved: string
  left: string
  spentPercent: number | null
  savedPercent: number | null
  previousExpenses: string
  expensesChange: number | null
}

export interface Pace {
  daysElapsed: number
  daysInMonth: number
  dailyAverage: string
  projected: string | null
  expenseCount: number
  biggest: MovementRow | null
}

export type CommitmentStatus = 'paid' | 'pending' | 'late'

export interface Commitment {
  /** `card-taxes`: the taxes of a card's summary, paid with what they cost. */
  kind: 'service' | 'card' | 'card-taxes' | 'loan'
  id: string
  title: string
  subtitle: string
  amount: string | null
  currency: string
  status: CommitmentStatus
  /** `amount` is an estimate: a service or a card's taxes not paid yet, in a projected month. */
  estimated: boolean
}

export interface Commitments {
  items: Commitment[]
  paid: Money[]
  /** What is still to pay with an amount: card and loan installments and, in a projected month, the estimates. */
  pending: Money[]
  /** Of `pending`, the installments: exact. */
  pendingInstallments: Money[]
  /** Of `pending`, the estimates of services and card taxes (projected months only). */
  pendingEstimated: Money[]
  /** What is still to pay without an amount (or estimate): «2 servicios». */
  pendingNote: string | null
  paidCount: number
  pendingCount: number
}

export interface BudgetRow {
  id: string
  categoryId: string
  categoryName: string
  currency: string
  budget: string
  spent: string
  remaining: string
  percent: number
  /** Yellow from this percent of the limit, reached. */
  warningPercent: number
  /** Red past this percent of the limit. */
  overPercent: number
  status: 'ok' | 'near' | 'over'
}

/** A budget in yellow or red, said by Rust. */
export interface BudgetAlert {
  budgetId: string
  category: string
  month: string
  status: 'near' | 'over'
  text: string
}

export interface CategoryRow {
  categoryId: string | null
  name: string
  currency: string
  amount: string
  percent: number
  count: number
  budget: BudgetRow | null
}

export interface HistoryPoint {
  month: string
  label: string
  income: string
  expenses: string
  saved: string
}

export interface CardDebt {
  id: string
  name: string
  remaining: Money[]
  installmentsLeft: number
  lastMonth: string | null
}

export interface MonthDue {
  month: string
  label: string
  amounts: Money[]
}

export interface LoanProgress {
  id: string
  name: string
  currency: string
  /** The total to pay, with interest. */
  amount: string
  paidCount: number
  count: number
  totalPaid: string
  percent: number
  /** What is still to pay: the unpaid installments, by what each should cost. */
  remaining: string
  installmentsLeft: number
  /** The month of the last installment still to pay. */
  lastMonth: string | null
}

/** Cards or loans on their own: paid of what is still running, what is left and what comes next. */
/** Cards, loans or both: what the month asks, what is owed and what comes next. */
export interface DebtSummary {
  /** To pay in the month: its installments, paid or not (and up to the current month, the late ones). */
  monthTotal: Money[]
  monthPaid: Money[]
  monthPending: Money[]
  /** What is owed: every unpaid installment, the month's included. */
  remaining: Money[]
  /** The installments of the next three months. */
  upcoming: MonthDue[]
  /** The month of the last installment still to pay. */
  lastMonth: string | null
}

/** What is owed; in a projected month, from that month on. Cards and loans go apart; `summary` adds both. */
export interface Debts {
  cards: CardDebt[]
  cardSummary: DebtSummary
  loans: LoanProgress[]
  loanSummary: DebtSummary
  summary: DebtSummary
}

export interface SavingsTotal {
  currency: string
  balance: string
  savedThisMonth: string
}

export interface FinanceOverview extends MonthNav {
  balance: Balance[]
  pace: Pace | null
  commitments: Commitments
  /** The budgets in yellow or red this month, red first. */
  budgetAlerts: BudgetAlert[]
  categories: CategoryRow[]
  history: HistoryPoint[]
  debts: Debts
  savings: SavingsTotal[]
  topExpenses: MovementRow[]
  recent: MovementRow[]
  empty: boolean
}

export interface Payment {
  movementId: string
  date: string
  amount: string
}

/** A service is only its name: the amount is the one of the month's payment. */
/** What something not paid yet should cost in a projected month: what its last payment did. */
export interface Estimate {
  amount: string
  currency: string
  /** The month of the payment it repeats. */
  month: string
}

export interface ServicePayment {
  id: string
  name: string
  paid: Payment | null
  currency: string | null
  /** Not paid in a projected month: what its last payment did cost. */
  estimate: Estimate | null
}

export interface InstallmentRow {
  purchaseId: string
  name: string
  number: number
  count: number
  month: string
  amount: string
  currency: string
  paid: Payment | null
  late: boolean
}

export interface PurchaseRow {
  id: string
  name: string
  category: string | null
  total: string
  currency: string
  count: number
  paidCount: number
  remaining: string
  firstMonth: string
  lastMonth: string
  finished: boolean
}

export interface CardMonth {
  id: string
  name: string
  installments: InstallmentRow[]
  total: Money[]
  pending: Money[]
  pendingCount: number
  debt: Money[]
  purchases: PurchaseRow[]
  /** The taxes of the month's summary (stamps and other charges): only when it has installments. */
  taxes: CardTaxes | null
  /** Those taxes not paid in a projected month: what the last ones did cost. */
  taxesEstimate: Estimate | null
}

export interface CardTaxes {
  paid: Payment | null
  currency: string
}

export interface LoanMonth {
  id: string
  name: string
  currency: string
  /** The total to pay, with interest. */
  amount: string
  count: number
  number: number | null
  /** What the month's installment should cost: its share of the total. */
  installmentAmount: string | null
  paid: Payment | null
  nextNumber: number | null
  paidCount: number
  totalPaid: string
  lateCount: number
  /** What the late installments should cost, when there are. */
  lateAmount: string | null
  finished: boolean
}

export interface FinancePayments extends MonthNav {
  services: ServicePayment[]
  cards: CardMonth[]
  loans: LoanMonth[]
  paid: Money[]
  /** What is still to pay with an amount: card and loan installments and, in a projected month, the estimates. */
  pending: Money[]
  /** Of `pending`, the installments: exact. */
  pendingInstallments: Money[]
  /** Of `pending`, the estimates (projected months only). */
  pendingEstimated: Money[]
  /** What is still to pay without an amount (or estimate). */
  pendingNote: string | null
}

export interface MovementFilter {
  kind: '' | 'expense' | 'income'
  categoryId: string
  search: string
}

export interface FilterOption {
  id: string
  name: string
}

export interface FinanceMovements extends MonthNav {
  rows: MovementRow[]
  income: Money[]
  expenses: Money[]
  categories: FilterOption[]
}

export interface SearchMonth {
  month: string
  label: string
  rows: MovementRow[]
}

export interface FinanceSearch {
  count: number
  page: number
  hasMore: boolean
  months: SearchMonth[]
  income: Money[]
  expenses: Money[]
}

export interface ReserveRow {
  id: string
  name: string
  currency: string
  balance: string
  goal: string | null
  goalPercent: number | null
  savedThisMonth: string
}

export interface SavingsRow {
  id: string
  kind: 'savings' | 'exchange'
  title: string
  reserve: string
  direction: 'deposit' | 'withdrawal'
  amount: string
  currency: string
  pesos: string | null
  date: string
  note: string
}

export interface FinanceSavings {
  reserves: ReserveRow[]
  totals: SavingsTotal[]
  dollarsInPesos: { quote: string; rate: number; pesos: string } | null
  movements: SavingsRow[]
  quotes: Array<{ kind: string; name: string; buy: number; sell: number; updatedAt: string }>
  quotesError: string | null
}

/** A kind of expense of «Métricas»: each one is a series of the chart. */
export type ExpenseKind = 'cards' | 'loans' | 'services' | 'card-taxes' | 'other'

export interface MetricsValue {
  key: ExpenseKind
  /** Paid in the month, by the day of the payment. */
  paid: string
  /** Still to pay in the month: installments, or an estimate. */
  expected: string
  /** `expected` is an estimate (services, card taxes, other expenses). */
  estimated: boolean
}

export interface MetricsMonth {
  month: string
  label: string
  longLabel: string
  current: boolean
  /** After the current month: only what is expected. */
  projected: boolean
  values: MetricsValue[]
  paid: string
  expected: string
  total: string
  estimated: boolean
}

export interface KindSummary {
  key: ExpenseKind
  label: string
  /** Paid a month, on average, in the last complete months with expenses. */
  average: string
  /** Expected next month. */
  next: string
  nextEstimated: boolean
}

/** «Métricas», as `finance_metrics.rs` builds it: in pesos. */
export interface FinanceMetrics {
  currentMonth: string
  series: Array<{ key: ExpenseKind; label: string }>
  months: MetricsMonth[]
  kinds: KindSummary[]
  average: string
  next: string
  nextEstimated: boolean
  notes: string[]
}
