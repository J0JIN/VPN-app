// 실제 창의 버튼을 사용자 마우스 없이 눌러 보는 손 검증용 스크립트. make test에는 들어가지 않는다.
// WebView2의 디버그 포트로 붙어 버튼의 click()을 부르고, 제목·띠·버튼의 변화를 시간과 함께 찍는다.
// 통과와 실패를 판정하지 않는다. 찍힌 흐름을 사람이 읽는다.
//
// 실행(가짜 서비스로 빌드한 디버그 실행 파일이 있어야 한다):
//   cd app && npm run build
//   cd src-tauri && cargo build --features fake
//   node ../tools/press.mjs <homevpn-app.exe의 경로>
// 의존성은 없다(Node 22의 fetch와 WebSocket). 포트 9333을 쓴다. 가짜 서비스의 명령은 src-tauri/src/fake.rs의 머리 주석에 있다.
import { spawn } from 'node:child_process';
import { writeFileSync } from 'node:fs';
import { join } from 'node:path';
const [exe] = process.argv.slice(2);
const fakeFile = join(process.env.TEMP, 'homevpn-fake.txt');
const sleep = ms => new Promise(resolve => setTimeout(resolve, ms));
const app = spawn(exe, [], { env: { ...process.env, WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS: '--remote-debugging-port=9333' }, stdio: 'ignore' });
let pages;
for (let tries = 0; tries < 30 && !pages?.length; tries++) {
  await sleep(500);
  try { pages = (await (await fetch('http://127.0.0.1:9333/json')).json()).filter(page => page.type === 'page'); } catch {}
}
const socket = new WebSocket(pages[0].webSocketDebuggerUrl);
await new Promise(resolve => (socket.onopen = resolve));
let id = 0; const waiting = new Map();
socket.onmessage = event => { const message = JSON.parse(event.data); waiting.get(message.id)?.(message.result); };
const evaluate = expression => new Promise(resolve => { waiting.set(++id, result => resolve(result?.result?.value)); socket.send(JSON.stringify({ id, method: 'Runtime.evaluate', params: { expression, returnByValue: true } })); });
const state = () => evaluate(`(() => { const text = s => document.querySelector(s)?.textContent ?? ''; return text('h1') + ' | ' + text('.net') + ' | ' + [...document.querySelectorAll('button.btn')].map(b => b.textContent + (b.getAttribute('aria-disabled') ? '(막힘)' : '') + (b.getAttribute('aria-busy') ? '(진행)' : '')).join(', ') + (document.querySelector('[role=alert]') ? ' | 실패 상자: ' + text('[role=alert]') : '') + ' | 초점: ' + (document.activeElement === document.body ? '없음' : document.activeElement?.getAttribute('aria-label') ?? document.activeElement?.textContent?.slice(0, 20) ?? ''); })()`);
const click = async label => { const found = await evaluate(`(() => { const b = [...document.querySelectorAll('button')].find(b => (b.getAttribute('aria-label') ?? b.textContent) === ${JSON.stringify(label)}); if (!b) return 'not found'; if (b.getAttribute('aria-disabled')) return 'disabled'; b.click(); return 'clicked'; })()`); console.log(`\n>> 누름 "${label}": ${found}`); };
const watch = async (seconds, step = 500) => { let last; for (let t = 0; t < seconds * 1000; t += step) { const now = await state(); if (now !== last) console.log(`  ${(t / 1000).toFixed(1)}s  ${now}`); last = now; await sleep(step); } };
const fake = lines => { writeFileSync(fakeFile, lines.join('\n')); console.log(`\n-- 가짜: ${lines.join('; ')}`); };
try {
  await watch(2);
  await evaluate(`[...document.querySelectorAll('button')].find(b => b.getAttribute('aria-label') === '집으로 연결').focus()`);
  await click('집으로 연결'); await watch(6);
  fake(['stale on']); await watch(1);
  await click('연결 해제'); await watch(4, 100);
  fake(['stale off', 'next fail']); await watch(6);
  await click('서울로 연결'); await watch(6);
  await click('다시 연결'); await watch(7, 250);
  await click('보호 없이 인터넷 쓰기…'); await watch(1);
  await click('해제하고 쓰기'); await watch(3, 100);
  fake(['fail connect']); await watch(6);
  await click('집으로 연결'); await watch(3);
  fake(['next direct', 'state connected', 'rules off']); await watch(7);
  await click('해제 후 다시 연결'); await watch(9, 250);
  fake(['state connected', 'rules off', 'leave never']); await watch(7);
  await click('해제 후 다시 연결'); await watch(3);
  fake(['service stopped']); await watch(7);
  fake(['service ok', 'leave fast', 'state off']); await watch(7);
  fake(['pending connect']); await watch(8);
} finally { app.kill(); socket.close(); }
