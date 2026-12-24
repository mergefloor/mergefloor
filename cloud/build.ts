/** Puts the files of the page into cloud/dist, for the static assets of the Worker. */
import { cpSync, mkdirSync, readFileSync, rmSync, writeFileSync } from 'node:fs'
import { join } from 'node:path'

const root = join(import.meta.dirname, '..')
const dist = join(import.meta.dirname, 'dist')
rmSync(dist, { recursive: true, force: true })
cpSync(join(root, 'public'), dist, { recursive: true })
cpSync(join(import.meta.dirname, 'pages'), dist, { recursive: true })
mkdirSync(join(dist, 'vendor'))
cpSync(join(root, 'node_modules/chart.js/dist/chart.umd.js'), join(dist, 'vendor/chart.js'))

// The Worker answers `/`, because it depends on the sign-in. So the page itself has another name.
const page = readFileSync(join(dist, 'index.html'), 'utf8')
const cloud = page.replace('<html lang="en">', '<html lang="en" data-mode="cloud">').replace('</head>', '  <script src="/cloud.js" type="module"></script>\n</head>')
if (!cloud.includes('data-mode') || !cloud.includes('/cloud.js')) throw new Error('public/index.html changed, so this build must change too')
writeFileSync(join(dist, 'app.html'), cloud)
rmSync(join(dist, 'index.html'))
