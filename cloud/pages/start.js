const TEXTS = {
  signin: 'The sign-in did not finish. Please try again.',
}
const text = TEXTS[new URLSearchParams(location.search).get('problem')]
if (text) {
  const node = document.getElementById('problem')
  node.textContent = text
  node.hidden = false
}
