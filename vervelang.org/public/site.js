import { milestones } from './roadmap.js'
const $ = (id) => document.getElementById(id)
const menu = $('menu')
function navigation(open) {
  menu.setAttribute('aria-expanded', String(open))
  $('nav').classList.toggle('open', open)
}
menu.onclick = () => navigation(menu.getAttribute('aria-expanded') !== 'true')
document.addEventListener('click', (e) => {
  if (!menu.contains(e.target)) navigation(false)
})
document.addEventListener('keydown', (e) => {
  if (e.key === 'Escape' && $('nav').classList.contains('open')) {
    navigation(false)
    menu.focus()
  }
})

const states = {
  active: 'In progress',
  complete: 'Complete',
  planned: 'Planned',
}
const now = milestones.find((m) => m.state === 'active')
const finished = milestones.filter((m) => m.state === 'complete')
const latest = finished.at(-1)
const focus = now ?? latest ?? milestones[0]
$('phase').textContent = now
  ? 'Research in progress · ' + now.id
  : latest
    ? 'Research update · ' + latest.id + ' complete'
    : 'Research roadmap'
$('progress').textContent = now
  ? 'Currently working on ' +
    now.id +
    ' — ' +
    now.title.toLowerCase() +
    '. Open a milestone to see what it takes to complete it.'
  : finished.length +
    ' of ' +
    milestones.length +
    ' milestones complete. Open a milestone to explore the work and its results.'
function append(parent, tag, text, cls) {
  const el = document.createElement(tag)
  el.textContent = text
  if (cls) el.className = cls
  parent.append(el)
  return el
}
for (const m of milestones) {
  const row = append($('stages'), 'details', '', 'stage')
  if (m === focus) {
    row.open = true
    row.classList.add('current')
  }
  const summary = append(row, 'summary', '')
  append(summary, 'span', m.id, 'mid')
  append(summary, 'span', m.title, 'topic')
  append(summary, 'span', states[m.state], 'status')
  const body = append(row, 'div', '', 'desc')
  append(body, 'p', m.summary)
  append(
    body,
    'p',
    (m.state === 'complete' ? 'Result — ' : 'Completion test — ') + m.goal,
  )
  if (m.evidence) append(body, 'a', m.evidence[0]).href = m.evidence[1]
}

const amount = $('amount'),
  bug = $('bug')
const presets = document.querySelectorAll('[data-amount]')
function update() {
  const cents = Number(amount.value)
  const approve = cents <= 5000
  const accept = bug.checked ? cents < 5000 : approve
  const money = '$' + (cents / 100).toFixed(2)
  $('value').textContent = money
  amount.setAttribute('aria-valuetext', money)
  presets.forEach((btn) =>
    btn.setAttribute('aria-pressed', Number(btn.dataset.amount) === cents),
  )
  $('expected').textContent = approve ? 'Accept' : 'Reject'
  $('actual').textContent = accept ? 'Accept' : 'Reject'
  $('outcome').classList.toggle('error', approve !== accept)
  $('outcome').textContent =
    approve !== accept
      ? 'Counterexample found. The bug rejects a valid withdrawal at exactly −$50.00.'
      : bug.checked
        ? 'Both agree here. Try $50.00 to expose the bug.'
        : accept
          ? 'Both accept. The new balance is −' + money + '.'
          : 'Both reject. The balance stays at $0.00.'
}
presets.forEach(
  (btn) =>
    (btn.onclick = () => {
      amount.value = btn.dataset.amount
      update()
    }),
)
amount.oninput = bug.onchange = update
$('reset').onclick = () => {
  amount.value = 5000
  bug.checked = false
  update()
}
update()

// A two-state illustration of the planned M4 integration check.
const repair = $('fix-rule')
const diagram = repair.closest('figure')
repair.onclick = () => {
  const fixed = diagram.classList.toggle('resolved')
  $('receipt-rule').textContent = fixed
    ? 'Print positive, zero and negative balances'
    : 'Print only nonnegative balances'
  $('draft-status').textContent = fixed ? 'Rules agree' : 'Conflicting rules'
  $('draft-detail').textContent = fixed
    ? 'The withdrawal succeeds and the receipt shows −$1. Both drafts now allow this outcome.'
    : 'A $1 withdrawal from $0 succeeds, but the receipt can’t display −$1.'
  repair.textContent = fixed
    ? 'Restore the original receipt rule'
    : 'Allow negative balances on receipts'
}
