// Writes the licence of each package that esbuild put in editor.js.
import { existsSync, readdirSync, readFileSync, writeFileSync } from 'node:fs'

const { outputs } = JSON.parse(readFileSync('build/meta.json'))
const used = Object.entries(outputs['editor.js'].inputs)
  .filter(([, { bytesInOutput }]) => bytesInOutput > 0)
  .map(([path]) => /^(.*node_modules\/(?:@[^/]+\/)?[^/]+)\//.exec(path)?.[1])
  .filter(Boolean)
const parts = [...new Set(used)].sort().map(dir => {
  const { name, version, license } = JSON.parse(readFileSync(`${dir}/package.json`))
  const file = readdirSync(dir).find(entry => /^licen[cs]e/i.test(entry))
  // The Tiptap packages without a licence file use the licence of the core.
  const path = file ? `${dir}/${file}` : name.startsWith('@tiptap/') ? 'node_modules/@tiptap/core/LICENSE.md' : ''
  if (!existsSync(path)) throw new Error(`${name} has no licence file`)
  return `${name} ${version} (${license})\n\n${readFileSync(path, 'utf8').trim()}\n`
})
writeFileSync('THIRD-PARTY-NOTICES.txt', `Licences of the packages in editor.js\n\n${parts.join('\n---\n\n')}`)
console.log(`${parts.length} licences`)
