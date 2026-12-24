// The parts of the page that only the hosted version has: the account, and the sign-out.
const $ = (id) => document.getElementById(id)

function form(action, ...children) {
  const node = document.createElement('form')
  node.method = 'post'
  node.action = action
  node.append(...children)
  return node
}
function button(text) {
  const node = document.createElement('button')
  node.textContent = text
  return node
}

const res = await fetch('/api/me')
if (res.status === 401) location.reload()
const me = await res.json()

const select = document.createElement('select')
select.name = 'id'
select.setAttribute('aria-label', 'Account')
select.append(...me.installations.map((i) => new Option(i.account, i.id, false, i.id === me.current)))
const choose = form('/accounts/select', select)
select.onchange = () => choose.submit()

const signOut = button('Sign out')
signOut.title = `Signed in as ${me.login}`
const header = $('choose').parentElement
$('choose').before(choose)
header.append(form('/accounts/refresh', button('Refresh accounts')), form('/logout', signOut))

// GitHub decides which repos the app can read, so the repos are chosen there.
for (const id of ['choose', 'choose-empty']) {
  $(id).textContent = 'Choose repos on GitHub'
  $(id).onclick = () => open(me.installUrl, '_blank', 'noopener')
}
$('empty').querySelector('p').textContent = 'MergeFloor reads your repos now. This page shows them in about a minute.'
