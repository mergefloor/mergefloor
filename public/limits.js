/** The max values that a person sets, and the silent alarm for each value over its max. */

import { $, HOUR, STATIONS, api, duration, el } from './common.js'

/** `place` is the path on the copy button of the tile or station that shows the value. */
const metric = (label, path, isTime, place = path) => ({ label, path, isTime, place })
const stations = Object.entries(STATIONS).filter(([key]) => key !== 'unknown')
const atStations = (suffix, value, isTime) => stations.map(([key, { label }]) => metric(label + suffix, `factory.stations.${key}.${value}`, isTime, `factory.stations.${key}`))

/** The server accepts the same paths, in crates/core/src/store/limits.rs. */
const GROUPS = {
  'All repos': [
    metric('Open PRs', 'total.open'),
    metric('Stale PRs', 'total.stale'),
    metric('Opened PRs', 'total.current.opened'),
    metric('Median time to merge', 'total.current.medianMergeMs', true),
  ],
  'Issue to merged PR': [['median', 'p50'], ['p95', 'p95'], ['p99', 'p99']].map(([name, key]) => metric(`Issue to merged PR, ${name}`, `lead.current.${key}`, true)),
  'PRs at each station': atStations('', 'count'),
  'Median wait at each station': atStations(', median wait', 'medianWaitMs', true),
}
const METRICS = Object.values(GROUPS).flat()

const valueAt = (data, path) => path.split('.').reduce((node, key) => node?.[key], data) ?? null
const show = (value, { isTime }) => (isTime ? duration(value) : String(value ?? 0))

/** The metrics over their max. A metric without a value is never over. */
const findOver = (data) => METRICS
  .map((m) => ({ ...m, value: valueAt(data, m.path), max: data.limits[m.path] }))
  .filter(({ value, max }) => value !== null && max !== undefined && value > max)

const TURN_MS = 1200
/** Makes a flashing light. A new light continues the turn of the old one, so an update does not restart it. */
const siren = () => el('span', { className: 'siren', 'aria-hidden': 'true', style: `--turn:-${Math.round(performance.now() % TURN_MS)}ms` })

const boxesOf = (place) => [...document.querySelectorAll(`.copy[data-path="${place}"]`)].map((copy) => copy.closest('.tile, .station-box')).filter(Boolean)

/** Tells which saved values the server cannot read. Each answer has a new code, so the first text stays. */
export function renderNotices({ notices }) {
  const box = $('notices')
  if (box.children.length !== notices.length) box.replaceChildren(...notices.map((textContent) => el('p', { textContent })))
}

/** Puts a siren on each tile and station over its max, and lists all of them at the top. */
export function renderAlarms(data) {
  for (const old of document.querySelectorAll('.alarm')) old.remove()
  for (const old of document.querySelectorAll('.over')) old.classList.remove('over')
  const over = findOver(data)
  for (const m of over) {
    const text = `${m.path.endsWith('.medianWaitMs') ? 'Wait over' : 'Over'} max ${show(m.max, m)}`
    for (const box of boxesOf(m.place)) {
      const plate = box.querySelector('.station') ?? box
      plate.classList.add('over')
      plate.append(el('span', { className: 'alarm' }, siren(), el('span', { textContent: text })))
    }
  }

  const banner = $('alarms')
  const texts = over.map((m) => `${m.label}: ${show(m.value, m)}, max ${show(m.max, m)}`)
  const key = over.map((m) => m.path).join()
  // The same alarms stay in place, so a screen reader does not say them again and the focus stays.
  if (banner.dataset.key === key) {
    banner.querySelectorAll('button').forEach((button, i) => { button.textContent = texts[i] })
    return
  }
  banner.dataset.key = key
  banner.hidden = !over.length
  const links = over.map((m, i) => el('button', { textContent: texts[i], title: 'Show this value', onclick: () => boxesOf(m.place)[0]?.scrollIntoView({ block: 'center' }) }))
  banner.replaceChildren(siren(), el('strong', { textContent: `${over.length} over max` }), el('div', { 'aria-live': 'off' }, ...links))
}

export function openLimits(data) {
  const field = (m) => {
    const max = data.limits[m.path]
    const value = max === undefined ? '' : m.isTime ? max / HOUR : max
    const now = valueAt(data, m.path)
    // The field takes hours, so the value beside it is in hours too.
    const nowText = m.isTime && now !== null ? (now / HOUR).toFixed(1) : show(now, m)
    return el('label', {},
      el('span', {}, m.label, el('span', { className: 'sub', textContent: ` now ${nowText}` })),
      el('input', { type: 'number', min: 0, step: 'any', name: m.path, placeholder: 'No max', value }),
      el('span', { className: 'sub', textContent: m.isTime ? 'hours' : 'PRs' }))
  }
  $('limits-rows').replaceChildren(...Object.entries(GROUPS).map(([title, metrics]) => el('fieldset', {}, el('legend', { textContent: title }), ...metrics.map(field))))
  $('limits-state').textContent = ''
  $('limits').showModal()
}

/** Saves the form. Gives true when the server accepted it. */
export async function saveLimits(event) {
  event.preventDefault()
  const limits = {}
  for (const { path, isTime } of METRICS) {
    const text = $('limits-form').elements[path].value
    if (text !== '') limits[path] = isTime ? Math.round(Number(text) * HOUR) : Number(text)
  }
  try {
    await api('/api/limits', { method: 'PUT', headers: { 'content-type': 'application/json' }, body: JSON.stringify(limits) })
    $('limits').close()
    return true
  } catch (e) {
    $('limits-state').textContent = e.message
    return false
  }
}
