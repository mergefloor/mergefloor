const TEXTS = {
  signin: 'The sign-in did not finish. Please try again.',
  github: 'GitHub does not answer now. Please try again soon.',
}
const text = TEXTS[new URLSearchParams(location.search).get('problem')]
if (text) {
  const node = document.getElementById('problem')
  node.textContent = text
  node.hidden = false
}
