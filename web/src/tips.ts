// Our own tooltips in place of the browser's: the `title` of any element is shown in a box of the
// UI's look next to it, on the mouse and on keyboard focus. The attribute moves to `data-tip` the
// first time the element is pointed at, so the browser's own tooltip never comes.

const DELAY_MS = 300

let box: HTMLDivElement | null = null
let cur: Element | null = null
let timer: number | undefined

/** The text of an element's tooltip; its `title` taken over (an icon without words keeps it as
 *  its accessible name). */
function tipOf(el: Element): string | null {
  const t = el.getAttribute('title')
  if (t !== null) {
    el.removeAttribute('title')
    if (t.trim()) {
      el.setAttribute('data-tip', t)
      if (!el.hasAttribute('aria-label') && !(el.textContent ?? '').trim()) el.setAttribute('aria-label', t)
    } else el.removeAttribute('data-tip')
  }
  return el.getAttribute('data-tip')
}

function place(el: Element) {
  if (!box) return
  const r = el.getBoundingClientRect()
  const b = box.getBoundingClientRect()
  const gap = 8
  let top = r.bottom + gap
  if (top + b.height > window.innerHeight - gap) top = Math.max(gap, r.top - b.height - gap)
  const left = Math.min(Math.max(gap, r.left + r.width / 2 - b.width / 2), window.innerWidth - b.width - gap)
  box.style.top = `${Math.round(top)}px`
  box.style.left = `${Math.round(left)}px`
}

function show(el: Element) {
  const text = tipOf(el)
  if (!text || !el.isConnected) return
  if (!box) {
    box = document.createElement('div')
    box.className = 'tip'
    box.setAttribute('role', 'tooltip')
    document.body.appendChild(box)
  }
  box.textContent = text
  box.classList.add('on')
  place(el)
}

function hide() {
  window.clearTimeout(timer)
  cur = null
  box?.classList.remove('on')
}

function aim(el: Element | null) {
  if (el === cur) return
  hide()
  if (!el) return
  cur = el
  // taken over at once: the browser's tooltip would come before ours otherwise
  tipOf(el)
  timer = window.setTimeout(() => cur === el && show(el), DELAY_MS)
}

const holder = (t: EventTarget | null) => (t instanceof Element ? t.closest('[title], [data-tip]') : null)

export function installTips() {
  document.addEventListener('mouseover', (e) => aim(holder(e.target)))
  document.addEventListener('mouseout', (e) => {
    if (cur && !(e.relatedTarget instanceof Node && cur.contains(e.relatedTarget))) hide()
  })
  document.addEventListener('focusin', (e) => {
    const el = holder(e.target)
    if (el && el instanceof HTMLElement && el.matches(':focus-visible')) aim(el)
  })
  document.addEventListener('focusout', hide)
  document.addEventListener('mousedown', hide, true)
  document.addEventListener('scroll', hide, true)
  window.addEventListener('resize', hide)
  document.addEventListener('keydown', (e) => e.key === 'Escape' && hide())
}
