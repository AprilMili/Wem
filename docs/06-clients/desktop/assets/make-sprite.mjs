import fs from 'node:fs'
import path from 'node:path'

const dir = 'wem-desktop/node_modules/lucide-react/dist/esm/icons'
const names = [
  'sparkles', 'menu', 'user-round', 'folder-tree', 'settings', 'chevron-left', 'chevron-right', 'chevron-down',
  'plus', 'x', 'file-text', 'file-code', 'folder', 'folder-open', 'book-open', 'wrench', 'check',
  'triangle-alert', 'loader-circle', 'shield-check', 'brain', 'cpu', 'arrow-up', 'history', 'copy', 'square',
  'circle-check', 'search', 'message-square', 'flask-conical', 'panel-left', 'panel-right', 'files',
]
let out = '<svg width="0" height="0" style="position:absolute" aria-hidden="true"><defs>'
for (const name of names) {
  const file = path.join(dir, `${name}.js`)
  if (!fs.existsSync(file)) {
    console.error('missing', name)
    continue
  }
  const src = fs.readFileSync(file, 'utf8')
  const m = src.match(/const __iconNode = \[([\s\S]*?)\];/)
  if (!m) {
    console.error('no node', name)
    continue
  }
  const body = m[1]
  const nodes = []
  const re = /\[\s*"(\w+)",\s*\{([\s\S]*?)\}\s*\]/g
  let mm
  while ((mm = re.exec(body))) {
    const tag = mm[1]
    const attrs = {}
    const ar = /(\w+):\s*"([^"]*)"/g
    let a
    while ((a = ar.exec(mm[2]))) attrs[a[1]] = a[2]
    const attrStr = Object.entries(attrs)
      .map(([k, v]) => `${k}="${v}"`)
      .join(' ')
    nodes.push(`<${tag} ${attrStr}/>`)
  }
  out += `<symbol id="i-${name}" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round">${nodes.join('')}</symbol>`
}
out += '</defs></svg>'
fs.writeFileSync('docs/06-clients/desktop/assets/mock/icons-sprite.html', out)
console.log('written', out.length)
