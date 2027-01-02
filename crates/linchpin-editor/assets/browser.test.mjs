// Runs the example host page in Chrome under a strict CSP.
//   cargo build -p linchpin-editor --example host
//   HOST_PAGE=<target>/debug/examples/host CHROME=/usr/bin/google-chrome npm run test:browser
// The Word, Excel and Google Docs clipboards below are simulations.
import assert from 'node:assert/strict'
import { execFileSync } from 'node:child_process'
import { mkdirSync, readFileSync } from 'node:fs'
import { createServer } from 'node:http'
import { after, before, describe, test } from 'node:test'
import puppeteer from 'puppeteer-core'

const CSP = "default-src 'none'; script-src 'self'; style-src 'self'; form-action 'self'"
const host = html => execFileSync(process.env.HOST_PAGE, { input: html })
const posts = new Map()
let saved = 0
const server = createServer(async (req, res) => {
  const url = new URL(req.url, 'http://localhost')
  if (req.method === 'POST') {
    let body = ''
    for await (const chunk of req) body += chunk
    posts.set(url.searchParams.get('t'), new URLSearchParams(body))
    return res.writeHead(200, { 'Content-Security-Policy': CSP }).end('saved')
  }
  const type = { '/editor.js': 'text/javascript', '/editor.css': 'text/css' }[url.pathname]
  if (type) return res.writeHead(200, { 'Content-Type': type }).end(readFileSync(new URL(`.${url.pathname}`, import.meta.url)))
  if (url.pathname !== '/') return res.writeHead(404).end()
  res.writeHead(200, { 'Content-Type': 'text/html', 'Content-Security-Policy': CSP }).end(host(url.searchParams.get('html') ?? ''))
})
let browser, base
before(async () => {
  mkdirSync('build', { recursive: true })
  await new Promise(done => server.listen(0, '127.0.0.1', done))
  base = `http://127.0.0.1:${server.address().port}`
  browser = await puppeteer.launch({ executablePath: process.env.CHROME ?? '/usr/bin/google-chrome', args: process.env.CI ? ['--no-sandbox'] : [] })
})
after(async () => { await browser?.close(); server.close() })

const SEEN = '#message .tiptap'
/** Open a page in its own context, so that tests can run together. */
async function open(html, run, { width = 1100, panel, js = true, touch = false, dark = false } = {}) {
  const context = await browser.createBrowserContext()
  const page = await context.newPage()
  const errors = []
  page.on('pageerror', error => errors.push(String(error)))
  page.on('console', message => { if (['error', 'warn'].includes(message.type()) && !/favicon/.test(message.location().url ?? '')) errors.push(message.text()) })
  await page.evaluateOnNewDocument(() => {
    window.violations = []
    document.addEventListener('securitypolicyviolation', e => window.violations.push(`${e.violatedDirective} ${e.blockedURI}`))
  })
  await page.setViewport({ width, height: 800, hasTouch: touch, isMobile: touch })
  await page.emulateMediaFeatures([{ name: 'prefers-color-scheme', value: dark ? 'dark' : 'light' }])
  await page.setJavaScriptEnabled(js)
  const key = String(++saved)
  if (panel) await page.evaluateOnNewDocument(px => document.addEventListener('DOMContentLoaded', () => { document.querySelector('form').style.width = `${px}px` }), panel)
  await page.goto(`${base}/?t=${key}&html=${encodeURIComponent(html)}`)
  const tools = {
    page,
    html: () => page.$eval('#message .lp-editor-rich', e => e.value),
    select: (from, to) => page.$eval(SEEN, (e, a, b) => { e.editor.view.focus(); e.editor.commands.setTextSelection({ from: a, to: b }) }, from, to),
    paste: (htmlCopy, text = '') => page.$eval(SEEN, (e, h, t) => {
      const data = new DataTransfer()
      if (h) data.setData('text/html', h)
      data.setData('text/plain', t)
      e.dispatchEvent(new ClipboardEvent('paste', { bubbles: true, cancelable: true, clipboardData: data }))
    }, htmlCopy, text),
    tool: async name => page.click(`#message .lp-tool-${name}`),
    shown: () => page.$$eval('#message .lp-editor-toolbar button', all => all.filter(b => b.getClientRects().length).map(b => /lp-tool-(\w+)/.exec(b.className)[1])),
    save: async () => { await Promise.all([page.waitForNavigation(), page.click('#save')]); return posts.get(key) },
  }
  try {
    await run(tools)
    if (js) {
      assert.deepEqual(await page.evaluate(() => window.violations), [], 'CSP violations')
      assert.deepEqual(errors, [], 'page errors')
    }
  } finally { await context.close() }
}

describe('editor', { concurrency: 4 }, () => {
  test('saved HTML opens and saves without a change', () => {
    const html = '<p class="lp-align-right"><span class="lp-font-georgia">A</span> &amp; <a href="https://example.test/?a=1&amp;b=2">link</a></p><ol start="3"><li><p>x</p></li></ol><table class="lp-table"><tbody><tr><th class="lp-th"><p>H</p></th><td colspan="2" class="lp-td lp-align-center"><p>1</p></td></tr></tbody></table><p></p>'
    return open(html, async ({ save, html: now }) => {
      const before = await now()
      const sent = await save()
      assert.equal(sent.get('message_html'), before)
      assert.equal(sent.has('message_plain'), false)
      // The server form of both must match.
      const value = page => /lp-editor-rich" name="message_html" value="([^"]*)"/.exec(page)[1]
      assert.equal(value(host(before).toString()), value(host(html).toString()))
    })
  })

  test('without JavaScript the plain text is sent', () => open('<p>One</p><p>Two</p>', async ({ page, save }) => {
    await page.type('#message textarea', 'NEW ')
    const sent = await save()
    assert.match(sent.get('message_plain'), /NEW/)
    assert.match(sent.get('message_plain'), /One\r\n/)
    assert.equal(sent.has('message_html'), false)
  }, { js: false }))

  test('each button and choice changes the text', () => open('<p>Test text</p>', async ({ page, html, select, tool }) => {
    for (const [name, tag] of [['bold', 'strong'], ['italic', 'em'], ['underline', 'u'], ['strike', 's'], ['bullets', 'ul'], ['numbers', 'ol']]) {
      await select(1, 5)
      await tool(name)
      assert.match(await html(), new RegExp(`<${tag}>`), name)
      assert.equal(await page.$eval(`#message .lp-tool-${name}`, e => e.getAttribute('aria-pressed')), 'true')
      await tool(name)
      assert.doesNotMatch(await html(), new RegExp(`<${tag}>`), name)
    }
    for (const menu of ['font', 'size', 'color', 'highlight', 'align']) {
      const choices = await page.$$eval(`#message-${menu} [data-choice]`, all => all.map(e => e.dataset.choice))
      assert.ok(choices.length >= 4)
      for (const choice of choices.filter(Boolean)) {
        await select(1, 5)
        await tool(menu)
        await page.click(`#message-${menu} [data-choice="${choice}"]`)
        assert.match(await html(), new RegExp(`class="[^"]*${choice}`), choice)
        assert.equal(await page.$eval(`#message-${menu} [data-choice="${choice}"]`, e => e.getAttribute('aria-checked')), 'true')
      }
    }
    await select(1, 5)
    await tool('highlight')
    await page.click('#message-highlight [data-choice=""]')
    assert.doesNotMatch(await html(), /lp-highlight/)
    // A list adds an empty last paragraph, so that the cursor can leave it.
    const plain = /^<p>Test text<\/p>(<p><\/p>)?$/
    await tool('clear')
    assert.match(await html(), plain)
    await tool('undo')
    assert.doesNotMatch(await html(), plain)
    await tool('redo')
    assert.match(await html(), plain)
  }))

  test('tables: add, edit and delete', () => open('<p>x</p>', async ({ page, html, select, tool }) => {
    await select(2, 2)
    await tool('table')
    await page.click('#message [data-grid="3x2"]')
    const count = async what => ((await html()).match(what) ?? []).length
    assert.deepEqual([await count(/<tr>/g), await count(/<th /g), await count(/<td /g)], [2, 3, 3])
    await page.keyboard.type('Cell')
    assert.match(await html(), /<th class="lp-th"><p>Cell/)
    for (const [action, rows, cells] of [['row-add', 3, 9], ['column-add', 3, 12], ['column-remove', 3, 9]]) {
      await tool('table')
      await page.click(`#message-table [data-action="${action}"]`)
      assert.deepEqual([await count(/<tr>/g), await count(/<t[hd] /g)], [rows, cells], action)
    }
    // The cursor is in the first column, so that column went.
    assert.doesNotMatch(await html(), /Cell|style=/)
    await tool('table')
    await page.click('#message-table [data-action="table-remove"]')
    assert.doesNotMatch(await html(), /<table/)
  }))

  test('links: add, refuse, change and remove', () => open('<p>See Quote now</p>', async ({ page, html, select, tool }) => {
    const url = '#message-link-url'
    await select(5, 10)
    await tool('link')
    assert.equal(await page.$eval('#message-link-text', e => e.value), 'Quote')
    await page.type(url, 'javascript:alert(1)')
    await page.keyboard.press('Enter')
    assert.equal(await page.$eval('#message-link-error', e => e.hidden), false)
    assert.doesNotMatch(await html(), /<a /)
    await page.$eval(url, e => { e.value = '' })
    await page.type(url, 'example.test/q')
    await page.keyboard.press('Enter')
    assert.equal(await html(), '<p>See <a href="https://example.test/q">Quote</a> now</p>')
    await select(7, 7)
    await tool('link')
    assert.equal(await page.$eval(url, e => e.value), 'https://example.test/q')
    await page.$eval('#message-link-text', e => { e.value = 'Offer' })
    await page.click('#message [data-link-action="add"]')
    assert.equal(await html(), '<p>See <a href="https://example.test/q">Offer</a> now</p>')
    await select(7, 7)
    await tool('link')
    await page.click('#message-link [data-action="link-remove"]')
    assert.equal(await html(), '<p>See Offer now</p>')
  }))

  const pasted = {
    'Word (simulation)': ['<html xmlns:o="urn:schemas-microsoft-com:office:office"><head><style>p.MsoNormal{margin:0}</style></head><body><!--StartFragment--><p class=MsoNormal style="margin:0"><b><span style="font-size:12.0pt;color:#B3261E">Word\nbold</span></b><o:p></o:p></p><table class=MsoTableGrid border=1 style="border-collapse:collapse"><tr style="height:1pt"><td width=100 style="width:75pt;padding:0"><p class=MsoNormal align=right style="text-align:right">W1</p></td><td><p>W2</p></td></tr></table><!--EndFragment--></body></html>',
      [/<strong>.*Word bold/, /lp-size-16/, /lp-color-red/, /<p class="lp-align-right">W1/, /W2/]],
    'Excel (simulation)': ['<html><head><style>td{mso-number-format:General}</style></head><body><table border=0 cellpadding=0 width=128 style="border-collapse:collapse;width:96pt"><col width=64 span=2 style="width:48pt"><tr height=20 style="height:15.0pt"><td height=20 width=64 style="height:15.0pt;width:48pt">Item</td><td align=right>4,800</td></tr></table></body></html>',
      [/Item/, /<td class="lp-td lp-align-right"><p>4,800/]],
    'Google Docs (simulation)': ['<meta charset="utf-8"><b style="font-weight:normal;" id="docs-internal-guid-1"><p dir="ltr" style="line-height:1.38"><span style="font-size:11pt;font-family:Arial,sans-serif;color:#000000;font-weight:700">Docs</span><span style="font-weight:400"> plain</span></p><div align="left"><table style="border:none"><colgroup><col width="100"></colgroup><tbody><tr style="height:0pt"><td style="border:solid #000 1pt"><p><span>D1</span></p></td></tr></tbody></table></div></b>',
      [/<strong><span class="lp-font-arial">Docs<\/span><\/strong> plain/, /D1/]],
    'broken and unsafe HTML': ['<p style=color:red onclick=x>Bad<img src=x onerror=alert(1)><a href="javascript:x">link</a><a href="https:example.test">short</a></p>',
      [/Bad.*link.*short/]],
  }
  for (const [name, [copy, expected]] of Object.entries(pasted)) {
    test(`paste: ${name}`, () => open('', async ({ page, html, paste }) => {
      await paste(copy, 'plain copy')
      for (const part of expected) assert.match(await html(), part)
      assert.doesNotMatch(await html(), /style=|plain copy|onclick|<img|href|<col|class="Mso/)
      const before = await html()
      await page.focus(SEEN)
      await page.keyboard.down('Control'); await page.keyboard.press('z'); await page.keyboard.up('Control')
      assert.notEqual(await html(), before)
      await page.keyboard.down('Control'); await page.keyboard.press('y'); await page.keyboard.up('Control')
      assert.equal(await html(), before)
    }))
  }

  test('paste uses the plain copy when the HTML shows no text', () => open('', async ({ html, paste }) => {
    await paste('<p><script>drop</script></p>', 'WRAPPER <b>\n\nsecond')
    await paste('<script>drop</script>', ' BARE')
    assert.match(await html(), /WRAPPER &lt;b&gt;.*second.*BARE/)
  }))

  test('paste uses the plain copy when the HTML is too complex', () => open('', async ({ page, html, paste }) => {
    await paste('<div>'.repeat(20000) + 'rich', 'plain copy')
    assert.match(await html(), /^<p>plain copy<\/p>$/)
    const note = () => page.$eval('#message .lp-editor-note', e => e.textContent)
    assert.equal(await note(), '')
    await paste('<div>'.repeat(20000) + '<style>HIDDEN</style>rich')
    assert.match(await html(), /^<p>plain copy<\/p>$/)
    assert.match(await note(), /too complex/)
  }))

  test('the text cannot grow past the size that the server accepts', () => open('', async ({ page, html, paste }) => {
    const note = () => page.$eval('#message .lp-editor-note', e => e.textContent)
    // Each item becomes two elements in the editor.
    await paste(`<ul>${'<li>x</li>'.repeat(10000)}</ul>`, 'x')
    assert.match(await note(), /too long/)
    assert.equal(await html(), '<p></p>')
    await paste(`<ul>${'<li>x</li>'.repeat(9900)}</ul>`, 'x')
    assert.equal(await note(), '')
    const first = await html()
    assert.equal(first.match(/<li>/g).length, 9900)
    await paste('<p>y</p>'.repeat(500), 'y')
    assert.match(await note(), /too long/)
    assert.equal(await html(), first)
    // Formatting adds elements too.
    await page.$eval(SEEN, e => e.editor.commands.selectAll())
    await page.click('#message .lp-tool-bold')
    assert.match(await note(), /too long/)
    assert.equal(await html(), first)
    // The example page opens the text with the server code.
    assert.match(host(first).toString(), /message_html/)
  }))

  test('spaces and rows stay after save and reopen', () => open('', async ({ page, html, paste }) => {
    await paste('<pre> Account  Debit\nTrust     100</pre>', 'x')
    await page.$eval(SEEN, e => e.editor.view.focus())
    await page.keyboard.type('   end')
    const spaces = value => value.replaceAll('&nbsp;', '\u00a0')
    const first = spaces(await html())
    assert.match(first.replaceAll('\u00a0', ' '), /<p> Account {2}Debit<br>Trust {5}100 {3}end/)
    assert.equal(/name="message_html" value="([^"]*)"/.exec(host(first).toString())[1].replaceAll('&lt;', '<').replaceAll('&gt;', '>').replaceAll('&quot;', '"'), first)
    await open(first, async again => assert.equal(spaces(await again.html()), first))
  }))

  for (const touch of [false, true]) test(`the row fits at every width${touch ? ', touch' : ''}`, () => open('<p>x</p>', async ({ page }) => {
    const bad = await page.evaluate(async () => {
      const found = []
      const [form, bar] = ['form', '#message .lp-editor-toolbar'].map(s => document.querySelector(s))
      for (let width = 240; width <= 1000; width += 2) {
        form.style.width = `${width}px`
        const all = [...bar.querySelectorAll('button')].filter(b => b.getClientRects().length).map(b => b.getBoundingClientRect())
        if (Math.max(...all.map(b => b.right)) > bar.getBoundingClientRect().right + 0.5 || new Set(all.map(b => b.top)).size > 1) found.push(width)
      }
      return found
    })
    assert.deepEqual(bad, [])
  }, { touch }))

  test('a menu near the bottom edge stays on the screen', () => open('<p>x</p>', async ({ page, tool }) => {
    await page.setViewport({ width: 390, height: 620, hasTouch: true, isMobile: true })
    await page.$eval('form', e => { e.style.marginTop = '550px' })
    for (const name of ['table', 'color', 'more', 'link']) {
      await tool(name)
      const box = await page.$eval(`#message-${name}`, e => { const r = e.getBoundingClientRect(); return [r.top, innerHeight - r.bottom, r.left, innerWidth - r.right, scrollY] })
      assert.ok(box.every(n => n >= 0), `${name} ${box}`)
      if (name === 'table') {
        const cells = await page.$$eval('#message [data-grid]', all => all.map(e => e.getBoundingClientRect()).filter(r => r.width).map(r => Math.min(r.width, r.height)))
        assert.equal(cells.length, 25)
        assert.ok(Math.min(...cells) >= 44)
      }
      await page.keyboard.press('Escape')
    }
    // The menu follows the toolbar when the page scrolls.
    await page.evaluate(() => { document.body.style.minHeight = '1600px' })
    await tool('table')
    await page.evaluate(() => new Promise(done => { scrollTo(0, 350); requestAnimationFrame(() => requestAnimationFrame(done)) }))
    const moved = await page.$eval('#message-table', e => { const r = e.getBoundingClientRect(); return [scrollY - 300, r.top, innerHeight - r.bottom] })
    assert.ok(moved.every(n => n >= 0), `after scroll ${moved}`)
    await page.keyboard.press('Escape')
    await page.evaluate(() => scrollTo(0, 0))
    // A short, narrow view: the menu scrolls inside the room that is left.
    await page.setViewport({ width: 272, height: 260, hasTouch: true, isMobile: true })
    await page.$eval('form', e => { e.style.marginTop = '110px' })
    await tool('more')
    await page.click('#message-more [data-menu="table"]')
    await page.waitForFunction(() => document.querySelector('#message-table').getBoundingClientRect().bottom <= innerHeight, { timeout: 3000 })
    const small = await page.$eval('#message-table', e => { const r = e.getBoundingClientRect(); return [r.top, innerHeight - r.bottom, e.clientWidth - e.scrollWidth, r.height - 44] })
    assert.ok(small.every(n => n >= 0), `${small}`)
  }, { width: 390, touch: true }))

  test('the focus goes to More when a tool leaves the row', () => open('<p>x</p>', async ({ page, select }) => {
    await select(1, 1)
    await page.keyboard.down('Shift'); await page.keyboard.press('Tab'); await page.keyboard.up('Shift')
    await page.keyboard.press('End')
    await page.$eval('form', e => { e.style.width = '400px' })
    await page.waitForFunction(() => document.activeElement.matches('#message .lp-tool-more'), { timeout: 3000 })
  }))

  test('copy and paste inside the editor', () => open('<p><strong>Bold</strong> text</p><table><tr><td>A</td><td>B</td></tr></table><p>end</p>', async ({ page, html }) => {
    await page.focus(SEEN)
    const press = async key => { await page.keyboard.down('Control'); await page.keyboard.press(key); await page.keyboard.up('Control') }
    const copied = await page.$eval(SEEN, e => {
      e.editor.commands.selectAll()
      const data = new DataTransfer()
      e.dispatchEvent(new ClipboardEvent('copy', { bubbles: true, cancelable: true, clipboardData: data }))
      return data.getData('text/html')
    })
    await press('End')
    await page.$eval(SEEN, (e, copy) => {
      e.editor.commands.focus('end')
      const data = new DataTransfer(); data.setData('text/html', copy)
      e.dispatchEvent(new ClipboardEvent('paste', { bubbles: true, cancelable: true, clipboardData: data }))
    }, copied)
    assert.equal((await html()).match(/<strong>Bold<\/strong>/g).length, 2)
    assert.equal((await html()).match(/<table/g).length, 2)
  }))

  const PHONE = ['bold', 'italic', 'color', 'bullets', 'link', 'table', 'more']
  const SIDE = ['font', 'size', 'bold', 'italic', 'underline', 'color', 'bullets', 'link', 'table', 'more']
  const sizes = [
    ['full', { width: 1100 }, null], ['side panel', { panel: 480 }, SIDE], ['small panel', { panel: 272 }, PHONE.filter(name => name !== 'table')], ['phone', { width: 390, touch: true }, PHONE],
    ['narrow phone', { width: 320, touch: true }, PHONE.filter(name => name !== 'table')], ['tablet', { width: 820, touch: true }, SIDE],
  ]
  for (const [name, view, expected] of sizes) for (const dark of [false, true]) {
    test(`layout: ${name}${dark ? ', dark' : ''}`, () => open('<p>Hello <span class="lp-color-red">red</span> <span class="lp-highlight-yellow">mark</span></p><table><tr><th>Work</th><th>Price</th></tr><tr><td>Floor</td><td align=right>$4,800</td></tr></table>', async ({ page, shown, tool }) => {
      const names = await shown()
      if (expected) assert.deepEqual(names, expected)
      else assert.equal(names.length, 16)
      const box = await page.$eval('#message .lp-editor-toolbar', e => {
        const boxes = [...e.querySelectorAll('button')].filter(b => b.getClientRects().length).map(b => b.getBoundingClientRect())
        return { tops: new Set(boxes.map(b => b.top)).size, least: Math.min(...boxes.map(b => Math.min(b.width, b.height))), fits: Math.max(...boxes.map(b => b.right)) <= e.getBoundingClientRect().right + 0.5, page: document.documentElement.scrollWidth <= innerWidth }
      })
      assert.deepEqual([box.tops, box.fits, box.page], [1, true, true])
      assert.ok(box.least >= (view.touch ? 44 : 36), `${box.least}px`)
      await page.screenshot({ path: `build/${name.replace(' ', '-')}${dark ? '-dark' : ''}.png` })
      if (!names.includes('more')) return
      // Each tool is in the row or in More, and can be pressed there.
      const items = await page.$$eval('#message-more button', all => all.map(b => b.dataset.menu ?? b.dataset.action))
      let seen = [...names]
      await tool('more')
      for (const item of items) {
        const reach = await page.$eval(`#message-more [data-menu="${item}"], #message-more [data-action="${item}"]`, e => {
          if (!e.getClientRects().length) return null
          e.scrollIntoView({ block: 'nearest' })
          const r = e.getBoundingClientRect()
          return r.left >= 0 && r.right <= innerWidth && e.contains(document.elementFromPoint(r.x + r.width / 2, r.y + r.height / 2))
        })
        if (reach !== null) { assert.equal(reach, true, item); assert.ok(!names.includes(item), `${item} twice`); seen.push(item) }
      }
      assert.equal(seen.length, 17)
      await page.screenshot({ path: `build/${name.replace(' ', '-')}${dark ? '-dark' : ''}-more.png` })
      await page.click('#message-more [data-menu="align"]')
      assert.equal(await page.$eval('#message-align', e => e.hidden), false)
      await page.click('#message-align [data-choice="lp-align-center"]')
      assert.equal(await page.$eval(SEEN, e => !!e.querySelector('.lp-align-center')), true)
    }, { ...view, dark }))
  }

  test('keyboard: one Tab stop, arrows, Escape', () => open('<p>Text</p>', async ({ page, select, html }) => {
    await select(1, 5)
    const active = () => page.evaluate(() => document.activeElement.className + (document.activeElement.dataset.choice ?? ''))
    await page.keyboard.down('Shift'); await page.keyboard.press('Tab'); await page.keyboard.up('Shift')
    assert.match(await active(), /lp-tool-font/)
    await page.keyboard.press('ArrowRight'); await page.keyboard.press('ArrowRight')
    assert.match(await active(), /lp-tool-bold/)
    await page.keyboard.press('Home'); await page.keyboard.press('ArrowLeft')
    assert.match(await active(), /lp-tool-clear/)
    await page.keyboard.press('Home'); await page.keyboard.press('Enter')
    assert.match(await active(), /lp-font-arial/)
    await page.keyboard.press('ArrowDown'); await page.keyboard.press('Enter')
    assert.match(await html(), /lp-font-georgia/)
    assert.match(await active(), /tiptap/)
    await page.keyboard.down('Shift'); await page.keyboard.press('Tab'); await page.keyboard.up('Shift')
    await page.keyboard.press('ArrowDown')
    await page.keyboard.press('Escape')
    assert.match(await active(), /tiptap/)
    assert.equal(await page.$$eval('#message .lp-editor-menu:not([hidden])', all => all.length), 0)
  }))

  test('host marks show and are not saved', () => open('<p>Valid until <strong>January</strong> 31</p>', async ({ page, html }) => {
    const before = await html()
    await page.$eval('#message', e => e.dispatchEvent(new CustomEvent('lp-editor-marks', { detail: ['until january'] })))
    assert.equal(await page.$$eval(`${SEEN} .lp-mark`, all => all.map(e => e.textContent).join('')), 'until January')
    assert.equal(await html(), before)
    await page.focus(SEEN); await page.keyboard.press('End'); await page.keyboard.type('!')
    assert.doesNotMatch(await html(), /lp-mark/)
    await page.keyboard.type('\u0130X')
    await page.$eval('#message', e => e.dispatchEvent(new CustomEvent('lp-editor-marks', { detail: ['x'] })))
    assert.equal(await page.$eval(`${SEEN} .lp-mark`, e => e.textContent), 'X')
    await page.$eval('#message', e => e.dispatchEvent(new CustomEvent('lp-editor-marks', { detail: [] })))
    assert.equal(await page.$(`${SEEN} .lp-mark`), null)
  }))

  test('two editors do not change each other', () => open('<p>Same</p>', async ({ page, html }) => {
    await page.$eval('#note .tiptap', e => e.editor.commands.selectAll())
    await page.click('#note .lp-tool-bold')
    assert.match(await page.$eval('#note .lp-editor-rich', e => e.value), /<strong>/)
    assert.equal(await html(), '<p>Same</p>')
    assert.equal(await page.$$eval('#note .lp-editor-toolbar button', all => all.length), 4)
  }))
})
