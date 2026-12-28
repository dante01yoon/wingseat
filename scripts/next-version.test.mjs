// When a push to main becomes a release, and as which version.
import assert from 'node:assert/strict'
import { execFileSync } from 'node:child_process'
import { mkdirSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from 'node:fs'
import { tmpdir } from 'node:os'
import { join } from 'node:path'
import { test } from 'node:test'

const script = join(import.meta.dirname, 'next-version.sh')

function repository(t, version) {
  const cwd = mkdtempSync(join(tmpdir(), 'wingseat-version-'))
  t.after(() => rmSync(cwd, { recursive: true }))
  const git = (...args) => execFileSync('git', ['-c', 'user.name=t', '-c', 'user.email=t@example.com', '-c', 'commit.gpgsign=false', '-c', 'tag.gpgsign=false', ...args], { cwd })
  const commit = (path, text) => {
    writeFileSync(join(cwd, path), text)
    git('add', '.')
    git('commit', '-qm', path)
  }
  for (const directory of ['src', 'web', 'docs']) mkdirSync(join(cwd, directory))
  git('init', '-q')
  writeFileSync(join(cwd, 'Cargo.toml'), `[package]\nname = "wingseat"\nversion = "${version}"\n\n[dependencies]\nqr = { version = "1" }\n`)
  commit('Cargo.lock', `[[package]]\nname = "other"\nversion = "0.2.0"\n\n[[package]]\nname = "wingseat"\nversion = "${version}"\n`)
  return {
    commit,
    tag: name => git('tag', name),
    next: () => execFileSync(script, { cwd, encoding: 'utf8', stdio: 'pipe' }).trim(),
    file: name => readFileSync(join(cwd, name), 'utf8'),
  }
}

test('a version without a tag is released as it is', t => {
  const repo = repository(t, '0.3.0')
  repo.tag('v0.2.0')
  assert.equal(repo.next(), '0.3.0')
})

test('documents, benches and page tests do not make a release', t => {
  const repo = repository(t, '0.2.0')
  repo.tag('v0.2.0')
  assert.equal(repo.next(), '')
  repo.commit('docs/ROADMAP.md', 'x')
  repo.commit('web/page.test.js', 'x')
  assert.equal(repo.next(), '')
})

for (const path of ['src/main.rs', 'web/page.js']) {
  test(`a change in ${path} raises the last number, for wingseat only`, t => {
    const repo = repository(t, '0.2.9')
    repo.tag('v0.2.9')
    repo.commit(path, 'x')
    assert.equal(repo.next(), '0.2.10')
    assert.match(repo.file('Cargo.toml'), /^version = "0\.2\.10"$/m)
    assert.match(repo.file('Cargo.toml'), /qr = \{ version = "1" \}/)
    assert.match(repo.file('Cargo.lock'), /"other"\nversion = "0\.2\.0"\n[^]*"wingseat"\nversion = "0\.2\.10"/)
  })
}

test('it refuses a version it cannot raise, and one that is behind the tags', t => {
  assert.throws(() => repository(t, '0.3.0-rc.1').next(), /not X\.Y\.Z/)
  const repo = repository(t, '0.2.0')
  repo.tag('v0.2.0')
  repo.tag('v0.2.1')
  repo.commit('src/main.rs', 'x')
  assert.throws(() => repo.next(), /behind/)
})
