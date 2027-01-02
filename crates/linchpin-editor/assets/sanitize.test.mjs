// The browser cleaner must give the same result as the Rust cleaner.
import assert from 'node:assert/strict'
import { readFileSync } from 'node:fs'
import test from 'node:test'
import { hasText, sanitizeHtml } from './build/sanitize.mjs'

const cases = JSON.parse(readFileSync(new URL('../tests/sanitize-cases.json', import.meta.url)))
for (const [name, input, expected] of cases) {
  test(name, () => {
    assert.equal(sanitizeHtml(input), expected)
    assert.equal(sanitizeHtml(expected), expected)
  })
}
for (const [open, count, end, accepted] of JSON.parse(readFileSync(new URL('../tests/limit-cases.json', import.meta.url)))) {
  test(`${open} ${count} times`, () => {
    const clean = () => sanitizeHtml(open.repeat(count) + end)
    if (accepted) assert.equal(sanitizeHtml(clean()), clean()); else assert.throws(clean, /too complex/)
  })
}
test('empty elements have no text', () => {
  assert.equal(hasText('<p></p><table><tbody></tbody></table>'), false)
  assert.equal(hasText('<p>a</p>'), true)
})
test('broken surrogate pairs do not stop the cleaner', () => {
  assert.match(sanitizeHtml('<p>a\uDC00\uDC00b</p>'), /^<p>a.*b<\/p>$/)
})
