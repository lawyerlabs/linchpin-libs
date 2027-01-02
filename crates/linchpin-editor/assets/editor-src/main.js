// One editor for each [data-lp-editor] element from `editor_html`.
import { Editor, Extension, Mark } from '@tiptap/core'
import { Plugin, PluginKey } from '@tiptap/pm/state'
import { Decoration, DecorationSet } from '@tiptap/pm/view'
import StarterKit from '@tiptap/starter-kit'
import { Table } from '@tiptap/extension-table'
import { TableRow } from '@tiptap/extension-table-row'
import { TableCell } from '@tiptap/extension-table-cell'
import { TableHeader } from '@tiptap/extension-table-header'
import allowlist from './allowlist.json'
import { MAX_ELEMENTS, hasText, isSafeUrl, sanitizeHtml, sanitizeSaved } from './sanitize.js'

// Content that reaches the editor is cleaned first, so a class is enough to
// read it back. Nothing here writes a style attribute.
const classOf = (el, property) => allowlist[property].map(([name]) => name).find(name => el.classList.contains(name)) ?? null

const valueMark = (name, property) => Mark.create({
  name,
  addAttributes: () => ({ value: { default: null, rendered: false } }),
  parseHTML: () => [{ tag: 'span', consuming: false, getAttrs: el => { const value = classOf(el, property); return value ? { value } : false } }],
  renderHTML: ({ mark }) => ['span', { class: mark.attrs.value }, 0],
})
const VALUE_MARKS = { font: 'lpFont', size: 'lpSize', color: 'lpColor', highlight: 'lpHighlight' }

const Align = Extension.create({
  name: 'lpAlign',
  addGlobalAttributes: () => [{
    types: ['paragraph', 'heading', 'tableCell', 'tableHeader'],
    attributes: { align: { default: null, parseHTML: el => classOf(el, 'text-align'), renderHTML: ({ align }) => align ? { class: align } : {} } },
  }],
})

// The package writes widths as inline styles. These versions write classes.
const cell = (node, tag, name) => node.extend({
  addAttributes: () => Object.fromEntries(['colspan', 'rowspan'].map(key => [key, {
    default: 1,
    parseHTML: el => Number(el.getAttribute(key)) || 1,
    renderHTML: attrs => attrs[key] > 1 ? { [key]: attrs[key] } : {},
  }]).concat([['colwidth', { default: null, rendered: false, parseHTML: () => null }]])),
  renderHTML: ({ HTMLAttributes: { class: align, ...rest } }) => [tag, { ...rest, class: [name, align].filter(Boolean).join(' ') }, 0],
})
const ClassTable = Table.extend({ renderHTML: () => ['table', { class: 'lp-table' }, ['tbody', 0]] })
  .configure({ resizable: false, View: null })

// Host marks are decorations. They are not part of the document.
// Only ASCII letters, so that the length of the text does not change.
const lower = letter => letter.toLowerCase()
const marksKey = new PluginKey('lpMarks')
function findPhrases(doc, phrases) {
  const found = []
  doc.descendants((node, pos) => {
    if (!node.isTextblock) return
    // One character for each position, so offsets match the document.
    const text = node.textBetween(0, node.content.size, '\n', '\ufffc').replace(/[A-Z]/g, lower)
    for (const phrase of phrases) {
      for (let at = text.indexOf(phrase); at >= 0; at = text.indexOf(phrase, at + phrase.length)) {
        found.push(Decoration.inline(pos + 1 + at, pos + 1 + at + phrase.length, { class: 'lp-mark' }))
      }
    }
  })
  return DecorationSet.create(doc, found)
}
const HostMarks = Extension.create({
  name: 'lpMarks',
  addProseMirrorPlugins: () => [new Plugin({
    key: marksKey,
    state: {
      init: () => ({ phrases: [], set: DecorationSet.empty }),
      apply(tr, old, _, state) {
        const phrases = tr.getMeta(marksKey) ?? old.phrases
        if (phrases === old.phrases && !tr.docChanged) return old
        return { phrases, set: findPhrases(state.doc, phrases) }
      },
    },
    props: { decorations(state) { return marksKey.getState(state).set } },
  })],
})

// The server refuses a document with too many elements, so the editor does
// not let the text grow past that size. The parsers add a few of their own.
const countElements = doc => {
  let elements = 10
  doc.descendants(node => { elements += node.isText ? node.marks.length : node.type.name === 'table' ? 2 : 1 })
  return elements
}
const SizeLimit = Extension.create({
  name: 'lpSizeLimit',
  addOptions: () => ({ onRefuse() {} }),
  addProseMirrorPlugins() {
    return [new Plugin({
      filterTransaction: (tr, state) => {
        if (!tr.docChanged) return true
        const count = countElements(tr.doc)
        if (count <= MAX_ELEMENTS || count <= countElements(state.doc)) return true
        this.options.onRefuse()
        return false
      },
    })]
  },
})
const TOO_LONG = 'The text is too long for this editor. The last change was not made.'
const TOO_LONG_TO_SAVE = 'This text is too long to save. Remove some of it first.'
const TOO_COMPLEX = 'This content is too complex to paste. Paste it as plain text.'

function start(root) {
  const find = selector => root.querySelector(selector)
  const all = selector => [...root.querySelectorAll(selector)]
  const [bar, toolbar, page, plain, rich] = ['.lp-editor-bar', '.lp-editor-toolbar', '.lp-editor-page', '.lp-editor-plain', '.lp-editor-rich'].map(find)

  let pasted = null // The last copy and its clean form.
  const note = find('.lp-editor-note')
  function clean(html) {
    if (pasted?.html === html) return pasted.clean
    try { return sanitizeHtml(html) } catch { note.textContent = TOO_COMPLEX; return '' }
  }
  // Browsers join repeated spaces in saved HTML, so some become no-break.
  const savedHtml = () => editor.getHTML()
    .replace(/ (?= )/g, '\u00a0').replace(/(<(?:p|h[1-3]|br)\b[^>]*>(?:<[^/][^>]*>)*) /g, '$1\u00a0')

  const editor = new Editor({
    element: page,
    injectCSS: false,
    extensions: [
      StarterKit.configure({
        heading: { levels: [1, 2, 3] }, code: false, codeBlock: false, horizontalRule: false,
        link: { openOnClick: false, autolink: false, isAllowedUri: isSafeUrl, HTMLAttributes: { target: null, rel: null, class: null } },
      }),
      ...Object.entries({ lpFont: 'font-family', lpSize: 'font-size', lpColor: 'color', lpHighlight: 'background-color' }).map(([name, property]) => valueMark(name, property)),
      Align, ClassTable, TableRow, cell(TableCell, 'td', 'lp-td'), cell(TableHeader, 'th', 'lp-th'), HostMarks,
      SizeLimit.configure({ onRefuse: () => { note.textContent = TOO_LONG } }),
    ],
    editorProps: {
      attributes: { role: 'textbox', 'aria-multiline': 'true', 'aria-label': plain.getAttribute('aria-label') },
      // Paste and drop both pass here.
      transformPastedHTML: clean,
    },
    content: sanitizeSaved(rich.value),
    onUpdate: () => {
      rich.value = savedHtml()
      root.dispatchEvent(new CustomEvent('lp-editor-change', { bubbles: true }))
    },
    onTransaction: () => refresh(),
  })

  page.addEventListener('paste', event => {
    note.textContent = ''
    const html = event.clipboardData?.getData('text/html')
    if (!html) return
    const text = event.clipboardData.getData('text/plain')
    pasted = null
    try { pasted = { html, clean: sanitizeHtml(html) } } catch { if (!text) note.textContent = TOO_COMPLEX }
    if (pasted && hasText(pasted.clean)) return
    // The HTML copy shows no text or is too complex. Use the plain copy.
    event.preventDefault()
    event.stopImmediatePropagation()
    if (text) editor.view.pasteText(text)
  }, true)

  root.addEventListener('lp-editor-marks', event => {
    const phrases = [...event.detail].map(phrase => String(phrase).replace(/[A-Z]/g, lower)).filter(Boolean)
    editor.view.dispatch(editor.state.tr.setMeta(marksKey, phrases))
  })

  // Tiptap moves the focus one frame later. Move it now, so no key is lost.
  function edit() {
    editor.view.focus()
    return editor.chain().focus()
  }

  // --- Menus ---
  const menus = all('.lp-editor-menu')
  const openers = all('[data-menu]')
  const visible = el => el.getClientRects().length > 0
  let opener = null
  function closeMenus() {
    for (const menu of menus) menu.hidden = true
    for (const button of openers) button.setAttribute('aria-expanded', 'false')
  }
  function openMenu(button) {
    const name = button.dataset.menu
    const wasOpen = button.getAttribute('aria-expanded') === 'true'
    // A menu from More hangs on the More button, which stays visible.
    const anchor = button.closest('.lp-editor-menu') ? opener : button
    closeMenus()
    if (wasOpen) return
    opener = anchor
    const menu = menus.find(item => item.dataset.name === name)
    anchor.setAttribute('aria-expanded', 'true')
    menu.hidden = false
    if (name === 'link') fillLink()
    refresh()
    placeMenu()
    const items = focusable(menu)
    ;(items.find(item => item.getAttribute('aria-checked') === 'true') ?? items[0])?.focus()
  }
  // Open on the side with more room, and scroll inside that room.
  function placeMenu() {
    const menu = menus.find(item => !item.hidden)
    if (!menu || !visible(opener)) return
    const box = bar.getBoundingClientRect()
    const view = window.visualViewport
    const top = view?.offsetTop ?? 0
    const height = view?.height ?? innerHeight
    const [over, under] = [box.top - top, top + height - box.bottom]
    menu.style.maxHeight = ''
    const above = menu.offsetHeight > under && over > under
    menu.classList.toggle('is-above', above)
    menu.style.maxHeight = `${Math.max(0, Math.min(height * 0.6, (above ? over : under) - 8))}px`
    const left = opener.getBoundingClientRect().left - box.left
    menu.style.left = `${Math.max(0, Math.min(left, bar.clientWidth - menu.offsetWidth))}px`
  }
  for (const type of ['resize', 'scroll']) window.visualViewport?.addEventListener(type, placeMenu)
  // The page or a panel around the editor can scroll under an open menu.
  document.addEventListener('scroll', event => { if (!bar.contains(event.target)) placeMenu() }, true)
  const focusable = el => [...el.querySelectorAll('button, input')].filter(visible)

  // --- Link form ---
  const linkText = find('[data-link="text"]')
  const linkUrl = find('[data-link="url"]')
  const linkError = find('[data-link="error"]')
  let linkWas = ''
  function fillLink() {
    if (editor.isActive('link')) editor.commands.extendMarkRange('link')
    const { from, to } = editor.state.selection
    linkWas = linkText.value = editor.state.doc.textBetween(from, to, ' ')
    linkUrl.value = editor.getAttributes('link').href ?? ''
    linkError.hidden = true
    linkUrl.removeAttribute('aria-invalid')
  }
  function addLink() {
    let url = linkUrl.value.trim()
    if (/^[\w-]+(\.[\w-]+)+([/?#]|$)/.test(url)) url = `https://${url}`
    else if (/^[^\s@:/]+@[^\s@:/]+$/.test(url)) url = `mailto:${url}`
    if (!isSafeUrl(url)) {
      linkError.hidden = false
      linkUrl.setAttribute('aria-invalid', 'true')
      linkUrl.focus()
      return
    }
    closeMenus()
    const chain = edit()
    const text = linkText.value || url
    // Keep the formatting of the selected text when the words are the same.
    if (linkWas && text === linkWas) chain.setLink({ href: url }).run()
    else chain.insertContent({ type: 'text', text, marks: [{ type: 'link', attrs: { href: url } }] }).run()
  }

  // --- Table grid ---
  const gridButtons = all('[data-grid]')
  const gridStatus = find('.lp-editor-grid-size')
  function showGrid(button) {
    const [cols, rows] = button.dataset.grid.split('x').map(Number)
    for (const item of gridButtons) {
      const [c, r] = item.dataset.grid.split('x').map(Number)
      item.classList.toggle('is-in', c <= cols && r <= rows)
    }
    gridStatus.textContent = button.getAttribute('aria-label')
  }

  // --- Actions ---
  const ACTIONS = {
    bold: chain => chain.toggleBold(), italic: chain => chain.toggleItalic(),
    underline: chain => chain.toggleUnderline(), strike: chain => chain.toggleStrike(),
    bullets: chain => chain.toggleBulletList(), numbers: chain => chain.toggleOrderedList(),
    undo: chain => chain.undo(), redo: chain => chain.redo(),
    clear: chain => chain.unsetAllMarks().clearNodes().updateAttributes('paragraph', { align: null }),
    'row-add': chain => chain.addRowAfter(), 'row-remove': chain => chain.deleteRow(),
    'column-add': chain => chain.addColumnAfter(), 'column-remove': chain => chain.deleteColumn(),
    'table-remove': chain => chain.deleteTable(), 'link-remove': chain => chain.unsetLink(),
  }
  const ACTIVE = { bold: 'bold', italic: 'italic', underline: 'underline', strike: 'strike', bullets: 'bulletList', numbers: 'orderedList' }

  function setAlign(chain, value) {
    for (const type of ['paragraph', 'heading']) chain.updateAttributes(type, { align: value })
    return chain
  }
  function choose(kind, value) {
    const chain = edit()
    if (kind === 'align') setAlign(chain, value).run()
    else if (value) chain.setMark(VALUE_MARKS[kind], { value }).run()
    else chain.unsetMark(VALUE_MARKS[kind]).run()
  }
  const current = kind => kind === 'align'
    ? ['paragraph', 'heading', 'tableCell', 'tableHeader'].map(type => editor.getAttributes(type).align).find(Boolean) ?? 'lp-align-left'
    : editor.getAttributes(VALUE_MARKS[kind]).value ?? { font: 'lp-font-arial', size: 'lp-size-14', color: 'lp-color-black' }[kind] ?? ''

  // Keep the text selection when a pointer presses a tool.
  bar.addEventListener('mousedown', event => { if (!event.target.closest('input')) event.preventDefault() })
  bar.addEventListener('click', event => {
    const button = event.target.closest('button')
    if (!button || button.getAttribute('aria-disabled') === 'true') return
    const { menu, action, choice, grid, linkAction } = button.dataset
    if (menu) return openMenu(button)
    if (linkAction === 'add') return addLink()
    closeMenus()
    if (linkAction === 'cancel') edit().run()
    else if (choice !== undefined) choose(button.closest('.lp-editor-menu').dataset.name, choice)
    else if (grid) {
      const [cols, rows] = grid.split('x').map(Number)
      edit().insertTable({ cols, rows, withHeaderRow: true }).run()
    } else if (ACTIONS[action]) ACTIONS[action](edit()).run()
  })
  for (const type of ['mouseover', 'focusin']) {
    bar.addEventListener(type, event => { const button = event.target.closest('[data-grid]'); if (button) showGrid(button) })
  }
  document.addEventListener('mousedown', event => { if (!bar.contains(event.target)) closeMenus() })
  root.addEventListener('focusout', event => { if (event.relatedTarget && !bar.contains(event.relatedTarget)) closeMenus() })

  // --- Keyboard: one Tab stop, arrows inside, Escape returns to the text ---
  const rowButtons = () => [...toolbar.querySelectorAll('button')].filter(visible)
  function setStop(button) {
    for (const item of toolbar.querySelectorAll('button')) item.tabIndex = item === button ? 0 : -1
  }
  toolbar.addEventListener('focusin', event => { const button = event.target.closest('button'); if (button) setStop(button) })
  let lastFocus = null
  document.addEventListener('focusin', event => { lastFocus = event.target })
  document.addEventListener('mousedown', () => { lastFocus = null })
  new ResizeObserver(() => {
    placeMenu()
    const shown = rowButtons()
    if (opener && !visible(opener)) closeMenus()
    // The focused tool went into More, so the focus goes to More.
    if (bar.contains(lastFocus) && !visible(lastFocus)) shown.at(-1)?.focus()
    if (shown.length && !shown.some(button => button.tabIndex === 0)) setStop(shown[0])
  }).observe(bar)
  bar.addEventListener('keydown', event => {
    if (event.key === 'Escape') { event.preventDefault(); closeMenus(); edit().run(); return }
    if (event.target.matches('input')) {
      // Enter must not submit the form around the editor.
      if (event.key === 'Enter') { event.preventDefault(); addLink() }
      return
    }
    const menu = event.target.closest('.lp-editor-menu')
    const items = menu ? focusable(menu) : rowButtons()
    const at = items.indexOf(event.target)
    if (at < 0) return
    const inGrid = event.target.dataset.grid
    const columns = items.filter(item => item.dataset.grid?.endsWith('x1')).length
    const step = { ArrowRight: 1, ArrowLeft: -1, ...(menu ? { ArrowDown: inGrid ? columns : 1, ArrowUp: inGrid ? -columns : -1 } : {}) }[event.key]
    let next = { Home: 0, End: items.length - 1 }[event.key]
    if (step) {
      next = at + step
      if (inGrid && !items[next]) next = at
      next = (next + items.length) % items.length
    } else if (!menu && event.key === 'ArrowDown' && event.target.dataset.menu) {
      event.preventDefault(); openMenu(event.target); return
    }
    if (next === undefined) return
    event.preventDefault()
    items[next].focus()
  })

  // --- State of the buttons ---
  function refresh() {
    if (!editor?.view) return
    for (const button of all('[data-action]')) {
      const { action } = button.dataset
      if (ACTIVE[action]) button.setAttribute(button.getAttribute('role') === 'menuitemcheckbox' ? 'aria-checked' : 'aria-pressed', String(editor.isActive(ACTIVE[action])))
      if (action === 'undo' || action === 'redo') button.setAttribute('aria-disabled', String(!editor.can()[action]()))
    }
    for (const kind of ['font', 'size', 'color', 'highlight', 'align']) {
      const value = current(kind)
      for (const item of all(`[data-name="${kind}"] [data-choice]`)) {
        const on = item.dataset.choice === value
        item.setAttribute('aria-checked', String(on))
        if (!on) continue
        for (const label of all(`[data-value="${kind}"]`)) label.textContent = item.textContent.trim()
      }
      for (const swatch of all(`[data-swatch="${kind}"]`)) swatch.setAttribute('class', `lp-swatch ${value}`)
    }
    const inTable = editor.isActive('table')
    for (const el of all('[data-when]')) el.hidden = (el.dataset.when === 'table') !== inTable
    for (const button of all('[data-action="link-remove"]')) button.hidden = !editor.isActive('link')
    for (const button of all('.lp-editor-toolbar [data-menu="link"]')) button.classList.toggle('is-on', editor.isActive('link'))
  }

  if (countElements(editor.state.doc) > MAX_ELEMENTS) note.textContent = TOO_LONG_TO_SAVE

  // From here the rich field is sent, and the plain field is not.
  rich.value = savedHtml()
  rich.disabled = false
  plain.disabled = true
  plain.hidden = true
  page.hidden = false
  bar.hidden = false
  closeMenus()
  setStop(rowButtons()[0])
  refresh()
}

for (const root of document.querySelectorAll('[data-lp-editor]')) start(root)
