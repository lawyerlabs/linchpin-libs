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
test('deep nesting keeps the text', () => assert.ok(sanitizeHtml('<div>'.repeat(5000) + 'deep').includes('deep')))
test('empty elements have no text', () => {
  assert.equal(hasText('<p></p><table><tbody></tbody></table>'), false)
  assert.equal(hasText('<p>a</p>'), true)
})
