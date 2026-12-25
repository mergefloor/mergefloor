const $ = (id) => document.getElementById(id)
const HOUR = 3_600_000
const DAY = 24 * HOUR
const REFRESH_MS = 60_000
const REPO_ROWS = 25
const TICKER_ITEMS = 30
const UNITS = { minute: 60_000, hour: HOUR, day: DAY, week: 7 * DAY }

/** The period as query fields. Null when the user did not fill it in yet. */
function spanFields() {
  const kind = $('window').value
  if (kind === 'last') {
    const count = Number($('last-count').value)
    return count > 0 ? { last: count * UNITS[$('last-unit').value] } : null
  }
  if (kind === 'range') {
    const [from, to] = [$('from').value, $('to').value].map((v) => (v ? new Date(v).getTime() : null))
    return from === null ? null : { from, ...(to !== null && { to }) }
  }
  return { window: kind }
}

/** Live data needs a period of a day or less that ends now. In a longer one, nobody can see the changes. */
function canBeLive() {
  const span = spanFields()
  return span !== null && (['1h', '24h'].includes(span.window) || span.last <= DAY)
}
let liveOn = false
/** The hosted version has a sign-in, and asks for new data instead of a stream. */
const isHosted = document.documentElement.dataset.mode === 'hosted'
const HOSTED_LIVE_MS = 20_000
const isLive = () => liveOn && canBeLive()

const STATUS = {
  stalled: ['✕', 'Stopped', 'Open PRs, but no merge in this period'],
  slowing: ['↓', 'Slowing', 'At least 30% fewer merges than in the period before'],
  steady: ['→', 'Running', 'About the same number of merges as in the period before'],
  faster: ['↑', 'Speeding up', 'At least 30% more merges than in the period before'],
  quiet: ['–', 'Idle', 'No open PRs and no merges'],
}
const STATUS_ORDER = Object.keys(STATUS)

function load(key, fallback) {
  try { return localStorage.getItem(key) ?? fallback } catch { return fallback }
}
function save(key, value) {
  try { localStorage.setItem(key, value) } catch { /* The choice then lasts for this page view only. */ }
}

let data = null
let available = null
let chart = null
let paceChart = null
let live = null
let source = null
let showAll = false
/** The station whose PRs the last table shows. Null shows the stale PRs. */
let picked = null
let lastRates = new Map()
let newestEvent = null
let requestId = 0
let typing
let sort = { key: 'rate', down: true }

/** Makes an element. Text goes through textContent, because PR titles are untrusted. */
function el(tag, props = {}, ...children) {
  const node = document.createElement(tag)
  for (const [k, v] of Object.entries(props)) {
    if (k in node) node[k] = v
    else node.setAttribute(k, v)
  }
  node.append(...children.filter((c) => c !== null && c !== undefined))
  return node
}

function duration(ms) {
  if (ms === null) return '–'
  if (ms < HOUR) return `${Math.max(1, Math.round(ms / 60_000))} min`
  if (ms < 2 * DAY) return `${(ms / HOUR).toFixed(1)} h`
  return `${(ms / DAY).toFixed(1)} d`
}
const ago = (t) => (t === null ? 'Never' : `${duration(data.now - t)} ago`)
const rate = (n) => (n === 0 ? '0' : n < 0.1 ? n.toFixed(3) : n < 10 ? n.toFixed(2) : n.toFixed(1))

async function api(path, options) {
  const res = await fetch(path, options)
  const body = res.headers.get('content-type')?.includes('json') ? await res.json() : null
  if (res.status === 401 && isHosted) location.reload()
  if (!res.ok) throw new Error(body?.error ?? `Request failed (${res.status})`)
  return body
}

async function refresh() {
  const id = ++requestId
  const span = spanFields()
  if (!span) return
  const query = new URLSearchParams({ ...span, stale: $('stale').value })
  if ($('filter').value.trim()) query.set('filter', $('filter').value)
  try {
    const next = await api(`/api/dashboard?${query}`)
    if (id !== requestId) return // A newer request replaced this one.
    data = next
    $('span-error').hidden = true
    if (!isLive() || isHosted) live = data.sync
    render()
  } catch (e) {
    if (id === requestId) {
      $('span-error').textContent = e.message
      $('span-error').hidden = false
      // Before the first answer, the rest of the page is hidden, so the text goes to the top.
      if (!data) $('sync-state').textContent = e.message
    }
  }
  // The longer views get no pushed updates, so ask again soon while a sync runs.
  if (id === requestId && !isLive() && data?.sync.running) setTimeout(() => { if (id === requestId) refresh() }, 3000)
}

function render() {
  const none = data.tracked.length === 0
  $('empty').hidden = !none
  $('content').hidden = none
  if (none) $('ticker').hidden = true
  renderSyncState()
  if (none) return
  renderFilter()
  renderTiles()
  renderFocus()
  if (isLive()) { renderPace(); renderTicker(); renderTape() }
  renderLead()
  renderLine()
  renderChart()
  renderQuotaChart()
  renderRepos()
  lastRates = new Map(data.repos.map((r) => [r.name, r.current.merged]))
  renderPrs()
  renderHeadingInfo()
  showLinked()
}

/** Shows the state of the live checks. A timer calls this each second. */
function renderSyncState() {
  const node = $('sync-state')
  if (!live) {
    node.dataset.state = 'off'
    node.textContent = 'Not connected. The page tries again.'
    return
  }
  const seconds = Math.max(0, Math.round((Date.now() - live.checkedAt) / 1000))
  const parts = []
  if (live.pausedUntil) parts.push(`Both GitHub quotas are low. Paused until ${clock(live.pausedUntil)}`)
  else parts.push(live.checkedAt ? `${isLive() ? 'Live · checked' : 'Checked'} ${seconds < 60 ? `${seconds} s` : duration(seconds * 1000)} ago` : 'First check in progress')
  if (!live.pausedUntil && live.way === 'rest') parts.push('uses REST, because GraphQL is low')
  const failed = data?.repos.filter((r) => r.error).length
  if (failed) parts.push(`${failed} repos failed`)
  const waiting = data?.repos.filter((r) => r.syncedAt === null && !r.error).length
  if (data?.historyLoads) parts.push(`${data.historyLoads} repos load their history`)
  if (waiting) parts.push(`${waiting} repos wait for the first sync`)
  node.dataset.state = live.pausedUntil ? 'paused' : isLive() ? 'live' : 'off'
  node.textContent = parts.join(' · ')
  if (live.spentLastHour) node.title = `GitHub points used by this app in the last hour: ${live.spentLastHour.graphql} GraphQL, ${live.spentLastHour.rest} REST. Budget for live checks: ${live.hourlyBudget} per hour.`
  renderQuotas()
}

const clock = (t) => new Date(t).toLocaleTimeString('en-GB', { hour: '2-digit', minute: '2-digit' })

/** The same rule as `glob` in src/pattern.ts. */
function glob(pattern) {
  return new RegExp(`^${pattern.split(/\*+/).map((s) => s.replace(/[\\^$.|?+()[\]{}]/g, '\\$&')).join('[^/]*')}$`, 'i')
}

const filterParts = () => $('filter').value.split(',').map((s) => s.trim()).filter(Boolean)

function setFilter(text) {
  clearTimeout(typing)
  if ($('filter').value !== text) $('filter').value = text
  save('filter', text)
  refresh()
}

/** Shows one button for each tracked pattern. Two active buttons show the repos of both. */
function renderFilter() {
  const parts = filterParts()
  const chip = (label, active, onclick) => {
    const button = el('button', { textContent: label, onclick })
    button.setAttribute('aria-pressed', active)
    return button
  }
  const focused = document.activeElement?.closest('#chips') ? document.activeElement.textContent : null
  $('chips').replaceChildren(
    chip('All', parts.length === 0, () => setFilter('')),
    ...data.patterns.map((p) => chip(p, parts.includes(p), () => {
      const now = filterParts()
      setFilter((now.includes(p) ? now.filter((x) => x !== p) : [...now, p]).join(', '))
    })))
  if (focused) [...$('chips').children].find((b) => b.textContent === focused)?.focus()
  $('filter-options').replaceChildren(...[...data.focus.rows.filter((r) => r.slot !== null).map((r) => `area:${r.name}`), ...data.patterns, ...data.tracked].map((value) => el('option', { value })))
}

/** Shows the change from the previous period. `goodUp` null means that no direction is good. */
function delta(now, before, format, goodUp) {
  if (now === null || before === null) return el('div', { className: 'note', textContent: 'No earlier value' })
  const d = now - before
  if (d === 0) return el('div', { className: 'note', textContent: 'Same as before' })
  const tone = goodUp === null ? '' : (d > 0) === goodUp ? 'good' : 'bad'
  return el('div', { className: 'note' },
    el('span', { className: tone, textContent: `${d > 0 ? '▲' : '▼'} ${format(Math.abs(d))}` }), ' vs period before')
}

/** The period in words, for the text that a person copies. */
function periodText() {
  const kind = $('window').value
  if (kind === 'last') return `Last ${$('last-count').value} ${$('last-unit').selectedOptions[0].textContent}`
  if (kind !== 'range') return $('window').selectedOptions[0].textContent
  const time = (t) => new Date(t).toLocaleString('en-GB', { dateStyle: 'medium', timeStyle: 'short' })
  return `${time(data.span.start)} to ${$('to').value ? time(data.span.end) : 'now'}`
}

/** Makes the text that tells an agent where a value is, what it means, and how to read it again. */
function infoText({ name, path, value, meaning, unit, filter = $('filter').value.trim() }) {
  const query = new URLSearchParams({ ...spanFields(), stale: $('stale').value, ...(filter && { filter }) })
  const page = `${location.origin}/?${query}#${encodeURIComponent(path)}`
  query.set('path', path)
  return [
    `Metric: ${name}`,
    `Value now: ${value}`,
    `Period: ${periodText()}`,
    `Repos: ${filter || 'all tracked repos'}`,
    `Meaning: ${meaning}`,
    `Page: ${page}`,
    ...(isHosted ? [] : [`Read it again (run this on the computer ${data.host}): curl -s '${location.origin}/api/dashboard?${query}'`]),
    ...(unit && !isHosted ? [`Unit in the answer: ${unit}`] : []),
  ].join('\n')
}

async function copyText(text) {
  try {
    await navigator.clipboard.writeText(text)
    return true
  } catch {
    // Pages without HTTPS do not have the clipboard API.
    const area = el('textarea', { value: text, style: 'position:fixed;opacity:0' })
    document.body.append(area)
    area.select()
    const done = document.execCommand('copy')
    area.remove()
    return done
  }
}

let toastTimer
function toast(text) {
  $('toast').textContent = text
  $('toast').classList.add('shown')
  clearTimeout(toastTimer)
  toastTimer = setTimeout(() => $('toast').classList.remove('shown'), 2500)
}

const COPY_ICON = '<svg viewBox="0 0 16 16" aria-hidden="true"><rect x="5.5" y="5.5" width="8" height="8" rx="1.5"/><path d="M10.5 5.5v-2A1.5 1.5 0 0 0 9 2H4a1.5 1.5 0 0 0-1.5 1.5v5A1.5 1.5 0 0 0 4 10h1.5"/></svg>'

function copyButton(info) {
  const button = el('button', {
    className: 'copy', type: 'button', title: 'Copy the path to this value, for an agent',
    onclick: async () => toast(await copyText(infoText(info)) ? `Copied: ${info.name}` : 'The browser did not allow the copy'),
  })
  button.setAttribute('aria-label', `Copy the path to ${info.name}`)
  button.dataset.path = info.path
  button.innerHTML = COPY_ICON
  return button
}

/** Puts a copy button in a heading. Other code can replace the heading text, so this runs after it. */
function headingInfo(id, info) {
  $(id).querySelector('.copy')?.remove()
  $(id).append(copyButton(info))
}

function renderHeadingInfo() {
  const { quotas } = data.sync
  headingInfo('focus-title', { name: 'Focus, the share of the work in each area', path: 'focus.rows', value: $('focus-verdict').textContent,
    meaning: 'Share of all PRs that opened, merged or closed in the period, for each area.', unit: 'share is a part of 1' })
  headingInfo('lead-title', { name: 'Issue to merged PR', path: 'lead.current', value: `median ${duration(data.lead.current.p50)}, p95 ${duration(data.lead.current.p95)}, p99 ${duration(data.lead.current.p99)}`, meaning: LEAD, unit: 'milliseconds' })
  headingInfo('line-title', { name: 'Production line', path: 'factory', value: $('verdict').textContent,
    meaning: 'The number of open PRs that wait at each station, and the biggest queues.', unit: 'count is PRs, medianWaitMs is milliseconds' })
  if (isLive()) headingInfo('pace-title', { name: 'Pace', path: 'line', value: `${rate(data.line.at(-1).perHour)} PRs per hour`, meaning: `Merged PRs per hour over time. Each point looks back ${data.span.trailLabel}.` })
  headingInfo('chart-title', { name: $('chart-title').textContent, path: 'total.buckets', value: `${data.total.current.merged} merged, ${data.total.current.opened} opened`, meaning: `Merged and opened PRs per ${data.span.bucketLabel}.` })
  if (quotas) headingInfo('quota-title', { name: 'GitHub quota of the account', path: 'sync.quotas', value: `GraphQL ${quotas.graphql.remaining} of ${quotas.graphql.limit} left, REST ${quotas.rest.remaining} of ${quotas.rest.limit} left`, meaning: 'Points that are left until the reset, for all tools of the account.' })
  headingInfo('repos-title', { name: 'Repos', path: 'repos', value: $('repos-title').textContent, meaning: 'All values for each repo.', unit: 'names that end in Ms are milliseconds' })
  headingInfo('stale-title', picked
    ? stationInfo(picked)
    : { name: 'Stale PRs', path: 'total.stale', value: $('stale-title').textContent, meaning: `Open PRs with no activity for ${$('stale').value} days or more. The list of all open PRs is at the path "open".` })
}

const LEAD = 'Time from the start of an issue to the merge of the PR that closes it. Each issue counts once.'

function stationInfo(key, repo) {
  const { count, medianWaitMs } = repo ?? data.factory.stations[key]
  return { name: `${STATIONS[key].label}${repo ? ` in ${repo.repo}` : ''}, a station of the production line`, path: `factory.stations.${key}`,
    value: `${count} PRs${count ? `, median wait ${duration(medianWaitMs)}` : ''}`, meaning: `Open PRs that ${STATIONS[key].does}.`,
    unit: 'count is PRs, medianWaitMs is milliseconds', ...(repo && { filter: repo.repo }) }
}

/** Draws a small graph. The pointer shows the value at a time in the note of the tile. */
function mini(values, format, note, zero) {
  const known = values.filter((v) => v !== null)
  const ns = 'http://www.w3.org/2000/svg'
  const svg = document.createElementNS(ns, 'svg')
  svg.setAttribute('class', 'mini')
  svg.setAttribute('viewBox', '0 0 100 30')
  svg.setAttribute('preserveAspectRatio', 'none')
  svg.setAttribute('role', 'img')
  if (known.length < 2) { svg.setAttribute('aria-label', 'Not enough data for a graph'); return svg }
  const [low, high] = [zero ? 0 : Math.min(...known), Math.max(...known)]
  svg.setAttribute('aria-label', `Graph for the period. Start ${format(known[0])}, end ${format(known.at(-1))}, lowest ${format(Math.min(...known))}, highest ${format(high)}.`)
  const x = (i) => (100 * i) / (values.length - 1)
  const y = (v) => (high === low ? 15 : 28 - (26 * (v - low)) / (high - low))
  const points = values.flatMap((v, i) => (v === null ? [] : [[x(i), y(v)]]))
  const line = `M${points.map((p) => p.map((n) => n.toFixed(2)).join(' ')).join('L')}`
  const shape = (tag, attributes) => {
    const node = document.createElementNS(ns, tag)
    for (const [k, v] of Object.entries(attributes)) node.setAttribute(k, v)
    svg.append(node)
    return node
  }
  shape('path', { class: 'area', d: `${line}L${points.at(-1)[0]} 30L${points[0][0]} 30Z` })
  shape('path', { class: 'line', d: line })
  const cursor = shape('line', { class: 'cursor', y1: 0, y2: 30, visibility: 'hidden' })
  const normal = [...note.childNodes]
  svg.onpointermove = (e) => {
    const box = svg.getBoundingClientRect()
    const i = Math.min(values.length - 1, Math.max(0, Math.round(((e.clientX - box.left) / box.width) * (values.length - 1))))
    cursor.setAttribute('x1', x(i))
    cursor.setAttribute('x2', x(i))
    cursor.setAttribute('visibility', 'visible')
    note.replaceChildren(el('strong', { textContent: values[i] === null ? 'No value' : format(values[i]) }), ` · ${bucketName(data.trends.at[i])}`)
  }
  svg.onpointerleave = () => { cursor.setAttribute('visibility', 'hidden'); note.replaceChildren(...normal) }
  return svg
}

/** True when the period ended before now. */
const isPast = () => data.now - data.span.end > 60_000

function make(label, value, note, values, format, zero, title, info, hero) {
  return el('div', { className: hero ? 'tile hero' : 'tile', title },
    el('div', { className: 'label' }, label, copyButton({ name: label, value, ...info })), el('div', { className: 'value', textContent: value }), note, mini(values, format, note, zero))
}

function renderLead() {
  const { issues, mergedPrs, linkedPrs, current, previous, line, slowest } = data.lead
  $('lead-body').hidden = issues === 0
  const cover = `${linkedPrs} of ${mergedPrs} merged PRs (${mergedPrs ? Math.round((100 * linkedPrs) / mergedPrs) : 0}%) close an issue on GitHub`
  $('lead-note').textContent = issues === 0
    ? `No times for this period: ${cover}. Write “Closes #12” in a PR to link its issue.`
    : `Time from the start of an issue to the merge of the PR that closes it, for ${issues} issue${issues === 1 ? '' : 's'}. ${cover}.`
      + (issues < 100 ? ' With fewer than 100 issues, p99 is the slowest issue.' : '')
  if (issues === 0) return
  const trail = `In the ${data.span.trailLabel} before each point`
  const tile = (label, key) => make(label, duration(current[key]), delta(current[key], previous[key], duration, false), line[key], duration, true, trail,
    { name: `Issue to merged PR, ${label}`, path: `lead.current.${key}`, meaning: `${LEAD} ${cover}.`, unit: 'milliseconds' })
  $('lead-tiles').replaceChildren(tile('Median (p50)', 'p50'), tile('p95', 'p95'), tile('p99', 'p99'))
  $('lead-slow').replaceChildren(...slowest.map((i) => el('li', {},
    el('strong', { textContent: duration(i.mergedAt - i.createdAt) }),
    el('a', { href: i.url, target: '_blank', rel: 'noreferrer', title: `${i.title} (closed by ${i.repo}#${i.pr})` },
      i.title, el('span', { className: 'sub', textContent: ` ${i.repo.split('/')[1]}#${i.number}` })))))
}

function renderTiles() {
  const { current: c, previous: p, open, stale } = data.total
  const t = data.trends
  const past = isPast()
  const trail = `In the ${data.span.trailLabel} before each point`
  /** The change since the start of the period. For open and stale PRs, more is worse. */
  const since = (values, extra) => {
    const d = values.at(-1) - values[0]
    return el('div', { className: 'note' },
      el('span', { className: d > 0 ? 'bad' : d < 0 ? 'good' : '', textContent: d ? `${d > 0 ? '▲' : '▼'} ${Math.abs(d)}` : 'No change' }), ` in this period${extra}`)
  }
  $('tiles').replaceChildren(
    make('Merged PRs per hour', rate(c.mergedPerHour), delta(c.mergedPerHour, p.mergedPerHour, rate, true), t.perHour, (v) => `${rate(v)} PR/h`, true, trail,
      { path: 'total.current.mergedPerHour', meaning: 'Merged PRs in the period, divided by its hours.' }, true),
    make('Merged', c.merged, delta(c.merged, p.merged, String, true), t.merged, String, true, trail,
      { name: 'Merged PRs', path: 'total.current.merged', meaning: 'PRs that merged in the period.' }),
    make('Opened', c.opened, delta(c.opened, p.opened, String, null), t.opened, String, true, trail,
      { name: 'Opened PRs', path: 'total.current.opened', meaning: 'PRs that opened in the period.' }),
    make('Median time to merge', duration(c.medianMergeMs), delta(c.medianMergeMs, p.medianMergeMs, duration, false), t.mergeMs, duration, true, trail,
      { path: 'total.current.medianMergeMs', meaning: 'Median time from the start of a PR to its merge.', unit: 'milliseconds' }),
    make(past ? 'Open at the end' : 'Open now', open, since(t.open, ''), t.open, String, false, 'Open PRs at each point',
      { name: 'Open PRs', path: 'total.open', meaning: 'PRs that are open at the end of the period.' }),
    make(past ? 'Stale at the end' : 'Stale now', stale, since(t.stale, open ? ` · ${Math.round((100 * stale) / open)}% of open` : ''), t.stale, String, false, 'Stale PRs at each point',
      { name: 'Stale PRs', path: 'total.stale', meaning: `Open PRs with no activity for ${$('stale').value} days or more, at the end of the period.` }),
  )
}

function bucketName(start) {
  const { start: from, end, bucket } = data.span
  const day = { day: 'numeric', month: 'short', ...(end - from > 300 * DAY && { year: '2-digit' }) }
  const hour = { hour: '2-digit', minute: '2-digit' }
  return new Date(start).toLocaleString('en-GB', bucket >= DAY ? day : end - from <= 7 * DAY && Date.now() - from < 8 * DAY ? { weekday: 'short', ...hour } : { ...day, ...hour })
}

/** The change of the merge count from the period before, as a stock change. */
function change(r) {
  const [now, before] = [r.current.merged, r.previous.merged]
  const tone = now > before ? 'good' : now < before ? 'bad' : ''
  const arrow = now > before ? '▲' : now < before ? '▼' : '•'
  const percent = before ? `${Math.abs(Math.round((100 * (now - before)) / before))}%` : now ? 'new' : '0%'
  return { tone, text: `${arrow} ${percent}`, value: before ? (now - before) / before : now ? Infinity : 0 }
}

const css = (name) => {
  const probe = document.body.appendChild(el('i', { style: `color:var(${name})` }))
  const color = getComputedStyle(probe).color
  probe.remove()
  return color
}

function renderPace() {
  const values = data.line.map((p) => p.perHour)
  const [first, last] = [values[0], values.at(-1)]
  const tone = last >= first ? 'good' : 'bad'
  const percent = first ? ` ${Math.abs(Math.round((100 * (last - first)) / first))}%` : ''
  $('pace-now').replaceChildren(
    el('strong', { textContent: `${rate(last)} PR/h ` }),
    el('span', { className: tone, textContent: last === first ? '• No change' : `${last > first ? '▲' : '▼'}${percent || ` ${rate(Math.abs(last - first))}`}` }),
    el('span', { className: 'sub', textContent: ` over this period. Each point looks back ${data.span.trailLabel}.` }))
  const color = css(tone === 'good' ? '--good' : '--bad')
  const [ink, grid] = [css('--muted'), css('--grid')]
  const labels = data.line.map((p) => bucketName(p.t))
  if (paceChart) {
    const set = paceChart.data.datasets[0]
    Object.assign(set, { data: values, borderColor: color, backgroundColor: color.replace('rgb(', 'rgba(').replace(')', ', .1)') })
    paceChart.data.labels = labels
    paceChart.options.scales.x.ticks.color = paceChart.options.scales.y.ticks.color = ink
    paceChart.options.scales.y.grid.color = paceChart.options.scales.x.border.color = grid
    paceChart.update()
    return
  }
  paceChart = new Chart($('pace'), {
    type: 'line',
    data: { labels, datasets: [{ label: 'Merged PRs per hour', data: values, borderColor: color, backgroundColor: color.replace('rgb(', 'rgba(').replace(')', ', .1)'), fill: true, borderWidth: 2, pointRadius: 0, pointHoverRadius: 5, tension: 0 }] },
    options: {
      animation: false, maintainAspectRatio: false,
      interaction: { mode: 'index', intersect: false },
      plugins: { legend: { display: false }, tooltip: { callbacks: { label: (c) => `${rate(c.parsed.y)} PR/h` } } },
      scales: {
        x: { grid: { display: false }, border: { color: grid }, ticks: { color: ink, maxRotation: 0, autoSkipPadding: 28 } },
        y: { beginAtZero: true, grid: { color: grid }, border: { display: false }, ticks: { color: ink, maxTicksLimit: 6 } },
      },
    },
  })
}

function renderTicker() {
  const items = data.repos.filter((r) => r.current.merged || r.previous.merged)
    .sort((a, b) => b.current.merged - a.current.merged).slice(0, TICKER_ITEMS)
  $('ticker').hidden = items.length === 0
  const cells = (copy) => items.map((r) => {
    const { tone, text } = change(r)
    const button = el('button', { onclick: () => setFilter(r.name) },
      el('strong', { textContent: r.name.split('/')[1] }), ` ${rate(r.current.mergedPerHour)} `, el('span', { className: tone, textContent: text }))
    // The second copy only makes the loop smooth.
    if (copy) { button.tabIndex = -1; button.setAttribute('aria-hidden', 'true') }
    return button
  })
  const time = `${Math.max(20, items.length * 5)}s`
  if ($('ticker-track').style.animationDuration !== time) $('ticker-track').style.animationDuration = time
  // Keep the focused item, because a live update must not take the keyboard focus away.
  if ($('ticker-track').contains(document.activeElement)) return
  $('ticker-track').replaceChildren(...cells(false), ...cells(true))
}

const EVENTS = { merged: ['▲ Merged', 'good'], opened: ['+ Opened', ''], closed: ['✕ Closed', 'bad'] }

function renderTape() {
  const previous = newestEvent
  newestEvent = { at: data.tape[0]?.at ?? 0, filter: $('filter').value }
  $('tape').replaceChildren(...data.tape.map((e) => {
    const [label, tone] = EVENTS[e.type]
    const isNew = previous?.filter === newestEvent.filter && e.at > previous.at
    const age = data.now - e.at
    return el('li', { className: isNew ? (e.type === 'closed' ? 'flash-down' : 'flash-up') : '' },
      el('span', { className: tone, textContent: label }),
      el('span', { className: 'repo', textContent: `${e.repo.split('/')[1]}#${e.number}`, title: e.repo }),
      el('time', { className: 'sub', dateTime: new Date(e.at).toISOString(), textContent: age < DAY ? clock(e.at) : `${duration(age)} ago` }),
      el('a', { href: e.url, target: '_blank', rel: 'noreferrer', textContent: e.title, title: e.title }))
  }))
}

function renderChart() {
  const { buckets } = data.total
  $('chart-title').textContent = `Merged and opened PRs per ${data.span.bucketLabel}`
  const labels = buckets.map((b) => bucketName(b.start))
  const bar = (label, key, color) => ({
    label, data: buckets.map((b) => b[key]), backgroundColor: color,
    borderRadius: 4, maxBarThickness: 24, categoryPercentage: 0.75, barPercentage: 0.9,
  })
  const datasets = [bar('Merged', 'merged', css('--s1')), bar('Opened', 'opened', css('--s2'))]
  const [ink, grid] = [css('--muted'), css('--grid')]
  chart?.destroy()
  chart = new Chart($('chart'), {
    type: 'bar',
    data: { labels, datasets },
    options: {
      animation: false, maintainAspectRatio: false,
      interaction: { mode: 'index', intersect: false },
      plugins: { legend: { display: false } },
      scales: {
        x: { grid: { display: false }, border: { color: grid }, ticks: { color: ink, maxRotation: 0, autoSkipPadding: 18 } },
        y: { beginAtZero: true, grid: { color: grid }, border: { display: false }, ticks: { color: ink, precision: 0 } },
      },
    },
  })
  $('chart-table').replaceChildren(
    el('thead', {}, el('tr', {}, el('th', { textContent: 'Start' }), el('th', { className: 'num', textContent: 'Merged' }), el('th', { className: 'num', textContent: 'Opened' }))),
    el('tbody', {}, ...buckets.map((b, i) => el('tr', {},
      el('td', { textContent: labels[i] }), el('td', { className: 'num', textContent: b.merged }), el('td', { className: 'num', textContent: b.opened })))),
  )
}

function sparkline(buckets) {
  // Group to at most 14 points, so that the line stays readable.
  const size = Math.ceil(buckets.length / 14)
  const points = []
  for (let i = 0; i < buckets.length; i += size) points.push(buckets.slice(i, i + size).reduce((n, b) => n + b.merged, 0))
  const max = Math.max(1, ...points)
  const ns = 'http://www.w3.org/2000/svg'
  const svg = document.createElementNS(ns, 'svg')
  svg.setAttribute('viewBox', '0 0 110 26')
  svg.setAttribute('class', 'spark')
  svg.setAttribute('role', 'img')
  svg.setAttribute('aria-label', `Merged PRs over time: ${points.join(', ')}`)
  const path = document.createElementNS(ns, 'path')
  path.setAttribute('d', points.map((v, i) => `${i ? 'L' : 'M'}${(2 + (i * 106) / (points.length - 1)).toFixed(1)} ${(23 - (v / max) * 20).toFixed(1)}`).join(''))
  svg.append(path)
  return svg
}

const COLUMNS = [
  { key: 'name', label: 'Repo', value: (r) => r.name.toLowerCase() },
  { key: 'status', label: 'Machine', value: (r) => STATUS_ORDER.indexOf(r.status) },
  { key: 'rate', label: 'PR/h', num: true, value: (r) => r.current.mergedPerHour },
  { key: 'change', label: 'Change', num: true, value: (r) => change(r).value },
  { key: 'trend', label: 'Merge trend' },
  { key: 'merged', label: 'Merged', num: true, value: (r) => r.current.merged },
  { key: 'opened', label: 'Opened', num: true, value: (r) => r.current.opened },
  { key: 'open', label: 'Open', num: true, value: (r) => r.open },
  { key: 'stale', label: 'Stale', num: true, value: (r) => r.stale },
  { key: 'time', label: 'Time to merge', num: true, value: (r) => r.current.medianMergeMs ?? -1 },
  { key: 'last', label: 'Last merge', num: true, value: (r) => r.lastMergedAt ?? 0 },
]

function renderRepos() {
  $('repos-title').textContent = data.repos.length === data.tracked.length
    ? `Repos: ${data.tracked.length}`
    : `Repos: ${data.repos.length} of ${data.tracked.length}`
  if (!data.repos.length) {
    $('more').hidden = true
    $('repos').replaceChildren(el('tbody', {}, el('tr', {}, el('td', { className: 'sub', textContent: 'No tracked repo matches this filter.' }))))
    return
  }
  const column = COLUMNS.find((c) => c.key === sort.key)
  const rows = data.repos.toSorted((a, b) => {
    const [x, y] = [column.value(a), column.value(b)]
    return (x < y ? -1 : x > y ? 1 : 0) * (sort.down ? -1 : 1)
  })
  $('more').hidden = rows.length <= REPO_ROWS
  $('more').textContent = showAll ? `Show the first ${REPO_ROWS}` : `Show all ${rows.length} repos`
  const head = COLUMNS.map((c) => {
    const active = c.key === sort.key
    const th = el('th', { className: c.num ? 'num' : '', scope: 'col' })
    if (!c.value) th.textContent = c.label
    else {
      if (active) th.setAttribute('aria-sort', sort.down ? 'descending' : 'ascending')
      th.append(el('button', {
        textContent: c.label + (active ? (sort.down ? ' ↓' : ' ↑') : ''),
        onclick: () => { sort = { key: c.key, down: active ? !sort.down : Boolean(c.num) }; renderRepos(); renderHeadingInfo() },
      }))
    }
    return th
  })
  const num = (textContent) => el('td', { className: 'num', textContent })
  $('repos').replaceChildren(el('thead', {}, el('tr', {}, ...head)), el('tbody', {}, ...rows.slice(0, showAll ? undefined : REPO_ROWS).map((r) => {
    const name = el('td', {}, el('button', {
      className: 'link', textContent: r.name, title: 'Show only this repo',
      onclick: () => { setFilter(r.name); scrollTo({ top: 0 }) },
    }), copyButton({
      name: `Repo ${r.name}`, path: `repos[${r.name}].current`, value: `${rate(r.current.mergedPerHour)} merged PRs per hour, ${r.current.merged} merged, ${r.open} open, ${r.stale} stale`,
      meaning: 'The pace of one repo in the period.', unit: 'names that end in Ms are milliseconds',
    }))
    if (r.error) name.append(el('div', { className: 'sub bad', textContent: `Sync failed: ${r.error.slice(0, 90)}` }))
    if (r.syncedAt === null) {
      const waiting = el('td', { className: 'sub', textContent: r.error ? 'No data' : 'First sync in progress…' })
      waiting.colSpan = COLUMNS.length - 1
      return el('tr', {}, name, waiting)
    }
    const [, label, hint] = STATUS[r.status]
    const move = change(r)
    const before = lastRates.get(r.name)
    const flash = !isLive() || before === undefined || before === r.current.merged ? '' : before < r.current.merged ? 'flash-up' : 'flash-down'
    return el('tr', { className: flash },
      name,
      el('td', {}, el('span', { className: 'status', 'data-lamp': r.status, textContent: label, title: hint })),
      num(rate(r.current.mergedPerHour)), el('td', { className: `num ${move.tone}`, textContent: move.text }), el('td', { className: move.tone }, sparkline(r.buckets)), num(r.current.merged), num(r.current.opened),
      num(r.open), num(r.stale), num(duration(r.current.medianMergeMs)), num(ago(r.lastMergedAt)))
  })))
}

function showStation(key, repo) {
  picked = key
  if (repo) setFilter(repo)
  renderLine()
  renderPrs()
  renderHeadingInfo()
  if (key) $('pr-card').scrollIntoView({ behavior: 'smooth', block: 'start' })
}

function renderPrs() {
  const days = Number($('stale').value)
  const list = data.open.filter((p) => (picked ? p.station === picked : data.now - p.updatedAt >= days * DAY))
  const count = picked ? data.factory.stations[picked]?.count ?? 0 : list.length
  $('stale-title').textContent = picked
    ? `${STATIONS[picked].label} now: ${count} PRs`
    : `Stale PRs now: ${count} with no activity for ${days} day${days > 1 ? 's' : ''} or more`
  $('show-stale').hidden = !picked
  if (!list.length) {
    $('stale-table').replaceChildren(el('tbody', {}, el('tr', {}, el('td', { className: 'sub', textContent: 'No PRs here.' }))))
    return
  }
  const shown = list.slice(0, 200)
  const num = (textContent) => el('td', { className: 'num', textContent })
  const rows = shown.map((p) => el('tr', {},
    el('td', { className: 'title' },
      el('a', { href: p.url, target: '_blank', rel: 'noreferrer', textContent: p.title }),
      el('div', { className: 'sub', textContent: `${p.repo}#${p.number} · ${p.author}` })),
    el('td', { textContent: STATIONS[p.station].label }),
    num(duration(data.now - p.stationSince)), num(duration(data.now - p.updatedAt)), num(duration(data.now - p.createdAt))))
  if (list.length > shown.length) rows.push(el('tr', {}, el('td', { className: 'sub', textContent: `The table shows the ${shown.length} oldest.` })))
  const head = ['PR', 'Waits at', 'Wait', 'No activity', 'Age'].map((textContent, i) => el('th', { className: i > 1 ? 'num' : '', textContent }))
  $('stale-table').replaceChildren(el('thead', {}, el('tr', {}, ...head)), el('tbody', {}, ...rows))
}

const STATIONS = {
  work: { label: 'In work', hint: 'Draft PRs', does: 'are drafts' },
  ci: { label: 'CI', hint: 'Checks run now', does: 'wait for CI to finish' },
  review: { label: 'Review', hint: 'A review is required', does: 'wait for a review' },
  ready: { label: 'Ready to merge', hint: 'No check, review or conflict blocks the merge', does: 'are ready, and wait for a merge' },
  conflict: { label: 'Conflicts', hint: 'The branch needs a rebase', does: 'have conflicts, and need a rebase' },
  ciFailed: { label: 'CI failed', hint: 'A check is red', does: 'have failed checks' },
  changes: { label: 'Changes requested', hint: 'The review asks for changes', does: 'need the changes from a review' },
  unknown: { label: 'Not inspected', hint: 'The next inspection finds the station', does: 'wait for an inspection' },
}

function renderLine() {
  const { stations, bottleneck, places } = data.factory
  const { opened, merged } = data.total.current
  $('line-title').textContent = isPast() ? 'Production line now, with intake and output of the period' : 'Production line'
  const note = (textContent) => el('div', { className: 'note', textContent })
  const plate = (key) => {
    const { count, medianWaitMs } = stations[key] ?? { count: 0, medianWaitMs: null }
    const worst = key === bottleneck
    const button = el('button', { className: worst ? 'station worst' : 'station', title: `${STATIONS[key].hint}. Click to see the PRs.`, onclick: () => showStation(picked === key ? null : key) },
      el('div', { className: 'label', textContent: STATIONS[key].label }),
      el('div', { className: 'value', textContent: count }),
      note(count ? `Median wait ${duration(medianWaitMs)}` : 'Empty'),
      worst ? el('div', { className: 'flag', textContent: '▲ Bottleneck' }) : null)
    button.setAttribute('aria-pressed', picked === key)
    return el('div', { className: 'station-box' }, button, copyButton(stationInfo(key)))
  }
  const end = (label, value, text, path) => el('div', { className: 'station-box' }, el('div', { className: 'station' },
    el('div', { className: 'label', textContent: label }), el('div', { className: 'value', textContent: value }), note(text)),
  copyButton({ name: `${label} of the production line`, path, value: `${value} PRs`, meaning: `${text}.` }))
  $('line').replaceChildren(
    el('div', { className: 'belt' }, end('Intake', opened, 'Opened in this period', 'total.current.opened'), plate('work'), plate('ci'), plate('review'), plate('ready'),
      end('Output', merged, 'Merged in this period', 'total.current.merged')),
    el('div', { className: 'rework' }, el('div', { className: 'label', textContent: 'Rework' }), plate('conflict'), plate('ciFailed'), plate('changes')))

  const balance = opened > merged ? `Intake is higher than output (${opened} in, ${merged} out), so queues can grow.`
    : `Output keeps up with intake (${opened} in, ${merged} out).`
  const old = data.sync.way === 'rest' ? ' CI and conflict states are from before the switch to REST.' : ''
  const missing = stations.unknown.count ? ` ${stations.unknown.count} PRs are not inspected yet.` : ''
  $('verdict').replaceChildren(...(bottleneck
    ? [el('strong', { textContent: `Bottleneck: ${STATIONS[bottleneck].label}. ` }), `${stations[bottleneck].count} PRs ${STATIONS[bottleneck].does}. `]
    : ['No bottleneck. ']), balance + missing + old)

  const max = places[0]?.count ?? 1
  $('places').replaceChildren(...places.map((p) => el('li', {}, el('button', { onclick: () => showStation(p.station, p.repo) },
    el('span', {}, el('span', { className: 'link-name', textContent: p.repo }), el('span', { className: 'sub', textContent: ` ${STATIONS[p.station].label}` })),
    el('span', { textContent: `${p.count} · ${duration(p.medianWaitMs)}` }),
    el('span', { className: 'bar' }, el('i', { style: `width:${(100 * p.count) / max}%` }))), copyButton(stationInfo(p.station, p)))))
}

let quotaChart = null

function renderQuotaChart() {
  const { points, runsOutAt } = data.quota
  const { quotas, spentLastHour, way } = data.sync
  const names = { graphql: 'GraphQL', rest: 'REST' }
  const parts = [way ? `This app now uses ${names[way]}.` : 'Both quotas are low, so this app waits.',
    spentLastHour ? `It used ${spentLastHour.graphql} GraphQL and ${spentLastHour.rest} REST points in the last hour.` : '']
  const warnings = Object.keys(names).filter((w) => runsOutAt[w])
    .map((w) => `⚠ ${names[w]} runs out at about ${clock(runsOutAt[w])} at this speed. It resets at ${clock(quotas[w].resetAt)}. `)
  $('quota-verdict').replaceChildren(...warnings.map((textContent) => el('strong', { className: 'bad', textContent })), parts.join(' '))

  const labels = points.map((p) => bucketName(p.at))
  const [ink, grid, surface] = [css('--muted'), css('--grid'), css('--surface')]
  const line = (label, key, color) => ({
    label, data: points.map((p) => p[key]), borderColor: color, backgroundColor: color, borderWidth: 2, tension: 0, pointHoverRadius: 5, clip: false,
    // A value with no neighbor has no line, so it gets a dot.
    pointRadius: points.map((p, i) => (p[key] !== null && (points[i - 1]?.[key] ?? null) === null && (points[i + 1]?.[key] ?? null) === null ? 4 : 0)),
    pointBorderColor: surface, pointBorderWidth: 2,
  })
  quotaChart?.destroy()
  quotaChart = new Chart($('quota-chart'), {
    type: 'line',
    data: { labels, datasets: [line('GraphQL', 'graphql', css('--s1')), line('REST', 'rest', css('--s2')),
      { label: 'Switch point', data: points.map(() => 80), borderColor: ink, borderWidth: 1, pointRadius: 0, pointHoverRadius: 0 }] },
    options: {
      animation: false, maintainAspectRatio: false, interaction: { mode: 'index', intersect: false },
      plugins: { legend: { display: false }, tooltip: { filter: (i) => i.datasetIndex < 2, callbacks: { label: (c) => `${c.dataset.label}: ${Math.round(c.parsed.y)}% used` } } },
      scales: {
        x: { grid: { display: false }, border: { color: grid }, ticks: { color: ink, maxRotation: 0, autoSkipPadding: 28 } },
        y: { min: 0, max: 100, grid: { color: grid }, border: { display: false }, ticks: { color: ink, stepSize: 25, callback: (v) => `${v}%` } },
      },
    },
  })
  const percent = (v) => el('td', { className: 'num', textContent: v === null ? '–' : `${Math.round(v)}%` })
  $('quota-table').replaceChildren(
    el('thead', {}, el('tr', {}, el('th', { textContent: 'Time' }), el('th', { className: 'num', textContent: 'GraphQL used' }), el('th', { className: 'num', textContent: 'REST used' }))),
    el('tbody', {}, ...points.map((p, i) => el('tr', {}, el('td', { textContent: labels[i] }), percent(p.graphql), percent(p.rest)))))
}

/** Shows the account quotas, because all tools share them. */
function renderQuotas() {
  if (!live?.quotas) return
  $('quotas').replaceChildren(...[['GraphQL', 'graphql'], ['REST', 'rest']].map(([name, way]) => {
    const q = live.quotas[way]
    const used = live.way === way ? ' · in use' : ''
    const reset = q.resetAt <= Date.now()
    const left = reset ? q.limit : q.remaining
    const percent = Math.round((100 * left) / q.limit)
    return el('div', { className: percent < 20 ? 'quota low' : 'quota', title: `${name}: ${left} of ${q.limit} points left for all your tools. Reset at ${clock(q.resetAt)}.${used && ' This app uses this API now.'}` },
      percent < 20 ? `⚠ ${name} ${percent}% left${used}` : `${name} ${percent}% left${used}`,
      el('div', { className: 'bar' }, el('i', { style: `width:${percent}%` })))
  }))
}

/** Dark text goes on yellow only. All other area colors take white text. */
const areaStyle = (slot) => (slot === null ? '--c:var(--c-other);--on:#fff' : `--c:var(--c${slot});--on:${slot === 3 ? '#0b0b0b' : '#fff'}`)
const share = (x) => (x > 0 && x < 0.01 ? '<1%' : `${Math.round(100 * x)}%`)

let focusChart = null

/** Hides a label that does not fit. The table has the same values. */
function fitFocusLabels() {
  for (const part of $('focus-bar').children) {
    part.firstChild.hidden = false
    part.firstChild.hidden = part.firstChild.offsetWidth > part.clientWidth
  }
}
addEventListener('resize', fitFocusLabels)

function renderFocus() {
  const { rows, total } = data.focus
  const ready = data.areas.length + data.topicAreas.length > 0
  $('focus-body').hidden = !ready || !total
  const verdict = $('focus-verdict')
  if (!ready) {
    verdict.textContent = 'Give your repos GitHub topics such as focus-coding or focus-social. Then you see which share of the work each area gets. You can also use Edit areas.'
    return
  }
  if (!total) {
    verdict.textContent = 'No PR opened, merged or closed in this period.'
    return
  }
  const points = (r) => (r.shareBefore === null ? null : Math.round(100 * r.share) - Math.round(100 * r.shareBefore))
  const move = (r) => {
    const p = points(r)
    return p === null ? 'No earlier value' : p === 0 ? '• Same' : `${p > 0 ? '▲' : '▼'} ${Math.abs(p)} point${Math.abs(p) === 1 ? '' : 's'}`
  }
  const active = rows.filter((r) => r.worked > 0)
  const main = active.reduce((a, b) => (b.worked > a.worked ? b : a))
  const biggest = rows.filter((r) => points(r)).sort((a, b) => Math.abs(points(b)) - Math.abs(points(a)))[0]
  verdict.replaceChildren(el('strong', { textContent: `Main focus: ${main.name}, ${share(main.share)} of the work. ` }),
    biggest ? `Biggest move: ${biggest.name} ${move(biggest)} from the period before.` : 'The focus did not move from the period before.')

  const pick = (r) => () => setFilter($('filter').value === `area:${r.name}` ? '' : `area:${r.name}`)
  $('focus-bar').replaceChildren(...active.map((r) => {
    const text = `${r.name}: ${r.worked} PRs, ${share(r.share)}`
    const part = el('button', { style: `${areaStyle(r.slot)};flex:${r.worked} 1 0`, title: text, onclick: pick(r) }, el('span', { textContent: `${r.name} ${share(r.share)}` }))
    part.setAttribute('aria-label', text)
    return part
  }))
  fitFocusLabels()

  const num = (textContent) => el('td', { className: 'num', textContent })
  const head = ['Area', 'Share', 'Change', 'PRs', 'Merged', 'Open', 'Most work in']
  $('focus-table').replaceChildren(
    el('thead', {}, el('tr', {}, ...head.map((textContent, i) => el('th', { textContent, className: i > 0 && i < 6 ? 'num' : '' })))),
    el('tbody', {}, ...rows.map((r) => el('tr', {},
      el('td', {}, el('i', { className: 'swatch', style: areaStyle(r.slot) }), el('button', { className: 'link', textContent: r.name, title: 'Show only this area', onclick: pick(r) }),
        copyButton({ name: `Focus on ${r.name}`, path: `focus.rows[${r.name}]`, value: `${share(r.share)} of the work, ${r.worked} PRs`, meaning: 'Share of all PRs that opened, merged or closed in the period.', unit: 'share is a part of 1' })),
      num(share(r.share)), num(move(r)), num(r.worked), num(r.merged), num(r.open),
      el('td', { className: 'sub wrap', textContent: r.top.map((t) => `${t.name.split('/')[1]} ${t.worked}`).join(', ') || '–' })))))

  $('focus-chart-title').textContent = `PRs worked on per ${data.span.bucketLabel}`
  const surface = css('--surface')
  const [ink, grid] = [css('--muted'), css('--grid')]
  focusChart?.destroy()
  focusChart = new Chart($('focus-chart'), {
    type: 'bar',
    data: {
      labels: data.total.buckets.map((b) => bucketName(b.start)),
      datasets: active.map((r) => ({
        label: r.name, data: r.buckets, backgroundColor: css(r.slot === null ? '--c-other' : `--c${r.slot}`),
        borderColor: surface, borderWidth: { top: 2 }, borderSkipped: false, maxBarThickness: 24, categoryPercentage: 0.8,
      })),
    },
    options: {
      animation: false, maintainAspectRatio: false, interaction: { mode: 'index', intersect: false },
      plugins: { legend: { display: false } },
      scales: {
        x: { stacked: true, grid: { display: false }, border: { color: grid }, ticks: { color: ink, maxRotation: 0, autoSkipPadding: 18 } },
        y: { stacked: true, beginAtZero: true, grid: { color: grid }, border: { display: false }, ticks: { color: ink, precision: 0, maxTicksLimit: 5 } },
      },
    },
  })
}

function areaRow(area = { name: '', patterns: '', slot: null }) {
  const row = el('div', { className: 'area-row' },
    el('input', { value: area.name, placeholder: 'Coding', 'aria-label': 'Area name', maxLength: 40 }),
    el('input', { value: area.patterns, placeholder: 'owner/name-*, topic:rust', 'aria-label': 'Repos and patterns', spellcheck: false }),
    el('button', { type: 'button', textContent: 'Remove', onclick: () => row.remove() }))
  row.dataset.slot = area.slot ?? ''
  return row
}

function openAreas() {
  $('areas-rows').replaceChildren(...(data.areas.length ? data.areas.map(areaRow) : [areaRow()]))
  $('areas-state').textContent = ''
  $('areas-topics').textContent = data.topicAreas.length ? `From GitHub topics: ${data.topicAreas.join(', ')}` : ''
  const rest = data.noArea
  $('areas-rest').textContent = rest.length ? `Not in an area: ${rest.slice(0, 12).join(', ')}${rest.length > 12 ? ` and ${rest.length - 12} more` : ''}` : 'Each tracked repo is in an area.'
  $('areas').showModal()
}

async function saveAreas(event) {
  event.preventDefault()
  const areas = [...$('areas-rows').children].map((row) => {
    const [name, patterns] = [...row.querySelectorAll('input')].map((i) => i.value.trim())
    return { name, patterns, slot: row.dataset.slot === '' ? null : Number(row.dataset.slot) }
  }).filter((a) => a.name || a.patterns)
  try {
    await api('/api/areas', { method: 'PUT', headers: { 'content-type': 'application/json' }, body: JSON.stringify(areas) })
    $('areas').close()
    // An area in the filter can have a new name now, so show all repos.
    if (/area:/i.test($('filter').value)) setFilter('')
    else refresh()
  } catch (e) {
    $('areas-state').textContent = e.message
  }
}

async function openPicker() {
  $('picker').showModal()
  $('search').value = ''
  $('search').focus()
  renderPicker()
  if (available) return
  $('picker-state').textContent = 'Loading your repos…'
  try {
    available = await api('/api/available')
    $('picker-state').textContent = ''
  } catch (e) {
    $('picker-state').textContent = `Cannot load your repos: ${e.message}`
  }
  renderPicker()
}

function renderPicker() {
  const text = $('search').value.trim().toLowerCase()
  const tracked = new Set(data?.tracked)
  const patterns = data?.patterns ?? []
  const inText = text.includes('*') ? glob(text) : { test: (n) => n.toLowerCase().includes(text) }
  const known = new Set(available?.map((r) => r.name))
  const all = [...[...tracked].filter((n) => !known.has(n)).map((name) => ({ name })), ...(available ?? [])]
  const matches = all.filter((r) => inText.test(r.name))
    .sort((a, b) => tracked.has(b.name) - tracked.has(a.name))
  if (/^[\w.-]+\/[\w.-]+$/.test(text) && !all.some((r) => r.name.toLowerCase() === text)) {
    matches.push({ name: $('search').value.trim(), custom: true })
  }
  const shown = patterns.filter((p) => !text || p.toLowerCase().includes(text) || inText.test(p))
  if (/^[\w.-]+\/[\w.*-]*\*[\w.*-]*$/.test(text) && !shown.some((p) => p.toLowerCase() === text)) shown.unshift($('search').value.trim())
  const rows = shown.map((p) => {
    const box = el('input', { type: 'checkbox', checked: patterns.includes(p), onchange: () => toggle(p, box) })
    const count = available ? `Pattern · ${all.filter((r) => glob(p).test(r.name)).length} repos, new ones too` : 'Pattern'
    return el('li', {}, el('label', {}, box, el('strong', { textContent: p }), el('span', { className: 'sub', textContent: count })))
  })
  const items = matches.slice(0, 150).map((r) => {
    const by = patterns.find((p) => glob(p).test(r.name))
    const info = r.custom ? 'Add this repo' : r.open === undefined ? '' : `${r.isFork ? 'Fork · ' : ''}${r.isPrivate ? 'Private' : 'Public'}${r.open === null ? '' : ` · ${r.open} open`}`
    const box = el('input', { type: 'checkbox', checked: tracked.has(r.name), disabled: Boolean(by), onchange: () => toggle(r.name, box) })
    return el('li', {}, el('label', {}, box, r.name, el('span', { className: 'sub', textContent: by ? `By ${by} · ${info}` : info })))
  })
  if (matches.length > 150) items.push(el('li', { className: 'sub', textContent: `${matches.length - 150} more. Use the search.` }))
  $('picker-list').replaceChildren(...rows, ...items)
}

async function toggle(name, box) {
  box.disabled = true
  $('picker-state').textContent = ''
  try {
    if (box.checked) await api('/api/repos', { method: 'POST', headers: { 'content-type': 'application/json' }, body: JSON.stringify({ name }) })
    else await api(`/api/repos/${name}`, { method: 'DELETE' })
    await refresh()
    if (name.includes('*')) return renderPicker()
  } catch (e) {
    box.checked = !box.checked
    $('picker-state').textContent = `${name}: ${e.message}`
  }
  box.disabled = false
}

for (const [id, fallback] of [['window', '24h'], ['last-count', '6'], ['last-unit', 'hour'], ['from', ''], ['to', '']]) $(id).value = load(id, fallback)
liveOn = load('live', 'off') === 'on'
$('stale').value = load('stale', '3')
$('filter').value = load('filter', '')
$('live-toggle').onclick = () => {
  liveOn = !liveOn
  save('live', liveOn ? 'on' : 'off')
  connect()
}
for (const id of ['window', 'last-count', 'last-unit', 'from', 'to']) $(id).onchange = () => {
  save(id, $(id).value)
  // A different period has other counts, and those are not live changes.
  lastRates = new Map()
  newestEvent = null
  connect()
}
$('stale').onchange = () => { save('stale', $('stale').value); refresh() }
$('filter').oninput = () => {
  clearTimeout(typing)
  typing = setTimeout(() => setFilter($('filter').value), 250)
}
$('choose').onclick = $('choose-empty').onclick = openPicker
$('picker-close').onclick = () => $('picker').close()
$('search').oninput = renderPicker
$('sync').onclick = async () => {
  try { await api('/api/sync', { method: 'POST' }) } catch { /* refresh() shows the problem. */ }
  refresh()
}
matchMedia('(prefers-color-scheme: dark)').addEventListener('change', () => { if (data?.repos.length) { if (isLive()) renderPace(); renderFocus(); renderChart(); renderQuotaChart() } })

$('edit-areas').onclick = openAreas
$('areas-close').onclick = () => $('areas').close()
$('areas-add').onclick = () => { const row = areaRow(); $('areas-rows').append(row); row.querySelector('input').focus() }
$('areas-form').onsubmit = saveAreas
$('show-stale').onclick = () => showStation(null)
$('more').onclick = () => { showAll = !showAll; renderRepos(); renderHeadingInfo() }
$('ticker-pause').onclick = () => {
  const paused = $('ticker').classList.toggle('paused')
  $('ticker-pause').textContent = paused ? 'Play' : 'Pause'
}

/** Reads the period and the filter from a copied link. Then the link leaves the address, so a reload keeps later changes. */
let linked = decodeURIComponent(location.hash.slice(1))
function readLink() {
  const query = new URLSearchParams(location.search)
  const set = (id, value) => { if (value !== null) $(id).value = value }
  const local = (ms) => new Date(Number(ms) - new Date(Number(ms)).getTimezoneOffset() * 60_000).toISOString().slice(0, 16)
  set('window', query.get('window'))
  set('stale', query.get('stale'))
  if (query.size) $('filter').value = query.get('filter') ?? ''
  if (query.has('last')) {
    const ms = Number(query.get('last'))
    const unit = Object.keys(UNITS).findLast((u) => ms % UNITS[u] === 0) ?? 'minute'
    set('window', 'last')
    set('last-count', String(ms / UNITS[unit]))
    set('last-unit', unit)
  } else if (query.has('from')) {
    set('window', 'range')
    set('from', local(query.get('from')))
    set('to', query.has('to') ? local(query.get('to')) : '')
  }
  if (location.search || location.hash) history.replaceState(null, '', location.pathname)
}

/** Shows the value that a copied link names. It runs once. */
function showLinked() {
  if (!linked) return
  const path = linked
  linked = ''
  if (path.startsWith('repos[')) { showAll = true; renderRepos(); renderHeadingInfo() }
  const place = document.querySelector(`.copy[data-path="${CSS.escape(path)}"]`)?.closest('.tile, .station-box, tr, .card')
  if (!place) return
  place.classList.add('found')
  place.scrollIntoView({ block: 'center' })
}

/** Gets pushed updates in the live views. A hidden tab disconnects, so the server then makes fewer GitHub calls. */
function connect() {
  source?.close()
  source = null
  document.body.classList.toggle('live', isLive())
  $('span-last').hidden = $('window').value !== 'last'
  $('span-range').hidden = $('window').value !== 'range'
  const toggle = $('live-toggle')
  toggle.disabled = !canBeLive()
  toggle.textContent = isLive() ? 'Live: on' : 'Live: off'
  toggle.setAttribute('aria-pressed', isLive())
  toggle.title = canBeLive() ? 'Checks GitHub more often, and shows the ticker, the pace line and the live tape' : 'Live needs a period of 24 hours or less that ends now'
  if (document.hidden) return
  refresh()
  if (!isLive() || isHosted) return
  source = new EventSource('/api/live')
  const read = (e) => { live = JSON.parse(e.data); renderSyncState() }
  source.addEventListener('status', read)
  source.addEventListener('change', (e) => {
    read(e)
    // Many repos can change in one check, so group the page updates.
    pending ??= setTimeout(() => { pending = undefined; refresh() }, 1000)
  })
  source.onerror = () => { live = null; renderSyncState() }
}
let pending
document.addEventListener('visibilitychange', connect)
setInterval(() => { if (!document.hidden && data) renderSyncState() }, 1000)
// The periods move with time, so the numbers change even when no PR does.
setInterval(() => { if (!document.hidden) refresh() }, REFRESH_MS)
if (isHosted) setInterval(() => { if (!document.hidden && isLive()) refresh() }, HOSTED_LIVE_MS)
try { readLink() } catch { /* The link has a value that is not valid, so the page shows the last view. */ }
connect()
