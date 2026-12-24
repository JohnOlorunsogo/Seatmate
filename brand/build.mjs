// Makes every picture of the brand again: `node brand/build.mjs`. Needs macOS.
//
// The screens are the real app with the made-up meetings of apps/desktop/src/demo.ts, so no
// picture ever shows a real conversation.
import { execFileSync, spawn } from 'node:child_process'
import { copyFileSync, mkdirSync, rmSync, writeFileSync } from 'node:fs'
import { dirname } from 'node:path'
import { fileURLToPath } from 'node:url'

process.chdir(dirname(dirname(fileURLToPath(import.meta.url))))
const OUT = 'target/brand'
const PORT = 5198
mkdirSync(`${OUT}/Seatmate.iconset`, { recursive: true })
mkdirSync('docs/images', { recursive: true })

const render = (name, jobs) =>
  new Promise((done, fail) => {
    writeFileSync(`${OUT}/${name}.json`, JSON.stringify(jobs))
    spawn('swift', ['brand/render.swift', `${OUT}/${name}.json`], { stdio: 'inherit' }).on(
      'exit',
      (code) => (code === 0 ? done() : fail(new Error(`${name} failed`))),
    )
  })

const HELPERS = `
  const wait = (ms) => new Promise((done) => setTimeout(done, ms))
  const press = async (label) => {
    [...document.querySelectorAll('button')].find((button) => button.innerText.trim().startsWith(label)).click()
    await wait(500)
  }
  await wait(1200)
`
const screen = (name, run, dark = false) => ({
  url: `http://localhost:${PORT}/?tour`,
  out: `${OUT}/${name}.png`,
  width: 1080,
  height: 720,
  scale: 2,
  dark,
  run: HELPERS + run,
})
const icon = (from, out, size) => ({
  url: from,
  out,
  width: size,
  height: size,
  run: "document.documentElement.setAttribute('width', '100%')",
})

const server = spawn(
  'npx',
  ['vite', '--port', String(PORT), '--strictPort'],
  { cwd: 'apps/desktop', stdio: ['ignore', 'ignore', 'inherit'], detached: true },
)
try {
  for (let tries = 0; ; tries++) {
    if (await fetch(`http://localhost:${PORT}`).then((page) => page.ok, () => false)) break
    if (server.exitCode !== null || tries > 50) throw new Error('the screens do not start')
    await new Promise((done) => setTimeout(done, 200))
  }
  await Promise.all([
    render('screens', [
      screen('summary', ''),
      screen('transcript', `
        await press('Transcript')
        document.querySelectorAll('.transcript li')[3].click()
        await wait(600)
        document.querySelector('audio').pause()
        await wait(300)
      `),
      screen('search', `
        const field = document.querySelector('input[type=search]')
        Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, 'value').set.call(field, 'container')
        field.dispatchEvent(new Event('input', { bubbles: true }))
        await wait(600)
        document.querySelector('.hit').click()
        await wait(700)
      `),
      screen('setup', `
        await press('Setup')
        document.querySelectorAll('.setup li h2')[3].scrollIntoView()
        document.querySelector('.setup').scrollBy(0, -28)
        await wait(400)
      `, true),
    ]),
    // Long enough to fill the picture with voices.
    render('live', [screen('recording', `
      await press('Record a meeting')
      await press('Everyone agreed')
      await wait(21_300)
    `, true)]),
    render('icons', [
      ...[16, 32, 128, 256, 512].flatMap((size) => [
        icon('brand/icon.svg', `${OUT}/Seatmate.iconset/icon_${size}x${size}.png`, size),
        icon('brand/icon.svg', `${OUT}/Seatmate.iconset/icon_${size}x${size}@2x.png`, size * 2),
      ]),
      icon('brand/tray.svg', 'apps/desktop/src-tauri/icons/tray.png', 44),
    ]),
  ])
} finally {
  // With everything it has started.
  if (server.exitCode === null) process.kill(-server.pid)
}

const framed = ['recording', 'summary', 'transcript', 'search', 'setup'].map((name) => ({
  url: `brand/frame.html?../${OUT}/${name}.png`,
  out: `docs/images/${name}.png`,
  width: 1176,
  height: 816,
  scale: 1.5,
}))
await render('pictures', [
  ...framed,
  { url: 'brand/banner.html', out: 'docs/images/banner.png', width: 1280, height: 640, scale: 2 },
])
copyFileSync(`${OUT}/Seatmate.iconset/icon_256x256.png`, 'apps/desktop/src-tauri/icons/icon.png')
execFileSync('iconutil', ['-c', 'icns', `${OUT}/Seatmate.iconset`, '-o', 'packaging/Seatmate.icns'])
rmSync(OUT, { recursive: true })
