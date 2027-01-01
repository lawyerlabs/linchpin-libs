// Cleans pasted HTML as a string, before it reaches the page. It applies the
// same rules as src/sanitize.rs; tests/sanitize-cases.json checks both.
import { defaultTreeAdapter, parseFragment } from 'parse5'
import allowlist from './allowlist.json'

const MAX_DEPTH = 48
// The same limits as src/dom.rs, on elements and not on text.
const MAX_PARSE_DEPTH = 200
const MAX_ELEMENTS = 200000
const HTML = 'http://www.w3.org/1999/xhtml'
const DROPPED = new Set(['script', 'style', 'iframe', 'object', 'embed', 'template', 'textarea', 'select', 'title', 'xmp', 'noembed', 'noframes', 'noscript'])
const SAME = new Set(['a', 'p', 'h1', 'h2', 'h3', 'ul', 'ol', 'li', 'blockquote', 'table', 'thead', 'tbody', 'tfoot', 'tr', 'th', 'td'])
const RENAMED = new Map(Object.entries({ b: 'strong', strong: 'strong', i: 'em', em: 'em', u: 'u', ins: 'u', s: 's', strike: 's', del: 's', h4: 'h3', h5: 'h3', h6: 'h3' }))
const BLOCKS = new Set(['div', 'section', 'article', 'header', 'footer', 'main', 'aside', 'nav', 'address', 'figure', 'figcaption', 'center', 'pre', 'dl', 'dt', 'dd', 'fieldset', 'form', 'details', 'summary'])
const ROLE = { table: 'lp-table', th: 'lp-th', td: 'lp-td' }
const ALIGNED = new Set(['p', 'h1', 'h2', 'h3', 'td', 'th'])

export function isSafeUrl(raw) {
  const url = raw.trim()
  if (/[\s<>\p{Cc}\u{feff}]/u.test(url)) return false
  const web = /^https?:\/\/([^/?#]*)/i.exec(url)
  if (web) return web[1] !== '' && !web[1].startsWith(':') && !/[@\\"']/.test(web[1])
  const mail = /^mailto:([^?]*)/i.exec(url)
  return !!mail && /^[^@]+@./.test(mail[1])
}

function normalize(property, raw) {
  const value = raw.trim().toLowerCase()
  if (property === 'font-family') return value.split(',')[0].trim().replace(/^["']+|["']+$/g, '').trim()
  if (property === 'font-size') {
    const size = /^([0-9.]+)\s*(px|pt)$/.exec(value)
    const number = size ? Number(size[1]) : NaN
    return Number.isNaN(number) ? null : (number * (size[2] === 'px' ? 100 : 400 / 3)).toFixed(0)
  }
  if (property === 'color' || property === 'background-color') {
    if (!value.startsWith('rgb(')) return value
    const rgb = /^rgb\(\s*(\d+)\s*,\s*(\d+)\s*,\s*(\d+)\s*\)$/.exec(value)?.slice(1).map(Number)
    return rgb?.every(n => n <= 255) ? '#' + rgb.map(n => n.toString(16).padStart(2, '0')).join('') : null
  }
  return value
}

function fromStyle(property, value) {
  const wanted = normalize(property, value)
  return wanted === null ? undefined : allowlist[property].find(([, , css]) => normalize(property, css) === wanted)?.[0]
}

const escapeHtml = s => s.replace(/&/g, '&amp;').replace(/"/g, '&quot;').replace(/</g, '&lt;').replace(/>/g, '&gt;').replace(/'/g, '&#39;')

function outputTags(tag, styles) {
  const style = property => styles.findLast(([key]) => key === property)?.[1] ?? ''
  if (tag === 'span') {
    const line = style('text-decoration') + style('text-decoration-line')
    const weight = style('font-weight')
    return ['span',
      (weight === 'bold' || (/^\d+$/.test(weight) && Number(weight) >= 600)) && 'strong',
      style('font-style') === 'italic' && 'em',
      line.includes('underline') && 'u',
      line.includes('line-through') && 's'].filter(Boolean)
  }
  // Google Docs puts a whole copy in <b style="font-weight:normal">.
  if ((tag === 'b' || tag === 'strong') && ['normal', '400'].includes(style('font-weight'))) return []
  if (SAME.has(tag)) return [tag]
  if (RENAMED.has(tag)) return [RENAMED.get(tag)]
  return BLOCKS.has(tag) ? ['div'] : []
}

function openTag(tag, attrs, styles) {
  const number = (name, max) => {
    const value = attrs.get(name) ?? ''
    return /^[0-9]+$/.test(value) && Number(value) >= 2 && Number(value) <= max ? ` ${name}="${Number(value)}"` : ''
  }
  let out = `<${tag}`
  if (tag === 'a' && isSafeUrl(attrs.get('href') ?? '')) out += ` href="${escapeHtml(attrs.get('href').trim())}"`
  if (tag === 'ol') out += number('start', 9999)
  if (tag === 'td' || tag === 'th') out += number('colspan', 100) + number('rowspan', 100)
  const given = (attrs.get('class') ?? '').split(/[\t\n\f\r ]+/)
  const classes = Object.keys(allowlist)
    .filter(property => property === 'text-align' ? ALIGNED.has(tag) : tag === 'span')
    .map(property => given.find(name => allowlist[property].some(([known]) => known === name))
      ?? styles.filter(([key]) => key === property || (key === 'background' && property === 'background-color'))
        .map(([, value]) => fromStyle(property, value)).find(Boolean)
      ?? (property === 'text-align' ? fromStyle(property, attrs.get('align') ?? '') : undefined))
  const all = [ROLE[tag], ...classes].filter(Boolean)
  return out + (all.length ? ` class="${all.join(' ')}"` : '') + '>'
}

const body = defaultTreeAdapter.createElement('body', HTML, [])

/** Parses, and throws when the input is too deep or has too many elements. */
function parseUntrusted(html) {
  let elements = 0 // parse5 makes one more element, in place of the body.
  const depths = new WeakMap()
  const templates = new WeakMap()
  const place = (parent, node) => {
    const depth = (depths.get(templates.get(parent) ?? parent) ?? 0) + 1
    depths.set(node, depth)
    if (depth > MAX_PARSE_DEPTH && node.tagName) throw new RangeError('The HTML is too complex')
  }
  return parseFragment(body, html, { treeAdapter: {
    ...defaultTreeAdapter,
    createElement(...args) {
      if (++elements > MAX_ELEMENTS) throw new RangeError('The HTML is too complex')
      return defaultTreeAdapter.createElement(...args)
    },
    setTemplateContent(template, content) { templates.set(content, template); defaultTreeAdapter.setTemplateContent(template, content) },
    appendChild(parent, node) { place(parent, node); defaultTreeAdapter.appendChild(parent, node) },
    insertBefore(parent, node, next) { place(parent, node); defaultTreeAdapter.insertBefore(parent, node, next) },
  } })
}

// Preformatted text keeps its rows and columns in a paragraph.
const INLINE = new Set(['span', 'strong', 'em', 'u', 's', 'a'])
const spacedText = (escaped, spaceIsLost) => escaped.replace(/\t/g, '    ').replace(/ {2}/g, '\u00a0\u00a0')
  .replace(/\n /g, '\n\u00a0').replace(spaceIsLost ? /^ / : /$^/, '\u00a0').replace(/\n/g, '<br>')

function serialize(root) {
  let out = ''
  const steps = root.childNodes.map(node => [node, false]).reverse()
  let depth = 0
  // A single space is lost at the start of a line, or after another space.
  let spaceIsLost = true
  while (steps.length) {
    const [node, outer] = steps.pop()
    if (typeof node === 'string') { out += `</${node}>`; depth--; spaceIsLost ||= !INLINE.has(node); continue }
    if (node.nodeName === '#text') {
      const escaped = escapeHtml(node.value)
      const text = outer ? spacedText(escaped, spaceIsLost) : escaped
      if (text) spaceIsLost = text.endsWith(' ') || text.endsWith('<br>')
      out += text
      continue
    }
    const tag = node.tagName
    if (!tag || node.namespaceURI !== HTML || DROPPED.has(tag)) continue
    if (tag === 'br') { out += '<br>'; spaceIsLost = true; continue }
    const attrs = new Map(node.attrs.map(a => [a.name, a.value]))
    const styles = (attrs.get('style') ?? '').split(';').filter(d => d.includes(':'))
      .map(d => [d.slice(0, d.indexOf(':')), d.slice(d.indexOf(':') + 1)].map(s => s.trim().toLowerCase()))
    if (depth < MAX_DEPTH) {
      for (const name of outputTags(tag, styles)) {
        out += tag === 'span' && name !== 'span' ? `<${name}>` : openTag(name, attrs, styles)
        steps.push([name, false])
        depth++
        spaceIsLost ||= !INLINE.has(name)
      }
    }
    const space = styles.findLast(([key]) => key === 'white-space')?.[1]
    const spaced = space ? ['pre', 'pre-wrap', 'break-spaces'].includes(space) : outer || tag === 'pre'
    for (let i = node.childNodes.length - 1; i >= 0; i--) steps.push([node.childNodes[i], spaced])
  }
  return out
}

const again = html => serialize(parseFragment(body, html))

/** Cleans HTML. Throws when it is too complex. */
export const sanitizeHtml = html => again(serialize(parseUntrusted(html)))

/** Cleans HTML that the server already cleaned. */
export const sanitizeSaved = html => again(html)

/** True when cleaned HTML shows something, and not only empty elements. */
export const hasText = clean => clean.replace(/<[^>]*>/g, '').trim() !== ''
