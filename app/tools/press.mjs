// 실제 창의 버튼을 사용자 마우스 없이 눌러 보는 손 검증용 스크립트. make test에는 들어가지 않는다.
// WebView2의 디버그 포트로 붙어 버튼의 click()을 부르고, 제목·띠·버튼의 변화를 시간과 함께 찍는다.
// 통과와 실패를 판정하지 않는다. 찍힌 흐름을 사람이 읽는다.
//
// 실행(가짜 서비스로 빌드한 디버그 실행 파일이 있어야 한다):
//   cd app && npm run build
//   cd src-tauri && cargo build --features fake
//   node ../tools/press.mjs <homevpn-app.exe의 경로>          창의 버튼과 트레이 항목
//   node ../tools/press.mjs <homevpn-app.exe의 경로> hidden   창 없이 띄워 알림 기록을 본다
//   node ../tools/press.mjs <homevpn-app.exe의 경로> lost     답을 받지 못한 명령의 상자와 알림
//   node ../tools/press.mjs <homevpn-app.exe의 경로> unseen   앱을 켰을 때 서비스가 연결을 시작하는 중이면 나오는 늦은 취소
//   node ../tools/press.mjs <homevpn-app.exe의 경로> noconfig 서비스가 설정 파일을 읽지 못할 때의 화면
//   node ../tools/press.mjs <homevpn-app.exe의 경로> pipe     가짜 파이프에 붙여 전송과 줄 해석을 본다(cargo build --features dev-pipe로 빌드한 것)
//   node ../tools/press.mjs <homevpn-app.exe의 경로> real     이 PC에 손댄다: 시작 시 실행을 두 번 눌러 처음대로 돌려놓고, 창을 닫아 숨기고,
//                                                            실제 알림 넷을 띄우고, 한 번 더 실행해 본다. 끝난 뒤 지우는 것은
//                                                            <exe> --forget(켜 둔 시작 시 실행도 지운다), 앱 데이터 폴더의
//                                                            closed-once 파일, 알림 센터
// real이 아니면 실제 알림은 띄우지 않고(HOMEVPN_QUIET_TOASTS) 보낸 알림의 기록만 끝에 찍는다. 창을 닫지 않는다.
// 의존성은 없다(Node 22의 fetch와 WebSocket). 포트 9333을 쓴다. 가짜 서비스의 명령은 src-tauri/src/fake.rs의 머리 주석에 있다.
import { execSync, spawn } from 'node:child_process';
import { existsSync, readFileSync, rmSync, writeFileSync } from 'node:fs';
import { join } from 'node:path';
const [exe, mode] = process.argv.slice(2);
const fakeFile = join(process.env.TEMP, 'homevpn-fake.txt');
const toastLog = join(process.env.TEMP, 'homevpn-toasts.log');
rmSync(toastLog, { force: true });
if (mode === 'unseen') writeFileSync(fakeFile, 'pending long');
// 개발 빌드의 시작 시 실행을 켜 둔 PC에서는 끝에 --forget을 부르지 않는다(그 등록까지 지운다).
let hadRun = true;
try { execSync('reg query HKCU\\Software\\Microsoft\\Windows\\CurrentVersion\\Run /v HomeVPN.Dev', { stdio: 'ignore' }); } catch { hadRun = false; }
let exited = false;
const sleep = ms => new Promise(resolve => setTimeout(resolve, ms));
// pipe: 가짜 파이프(tools/fake-pipe.mjs)를 띄우고 --features dev-pipe로 빌드한 앱을 거기에 붙인다.
const pipeName = `HomeVPN-dev-${process.pid}`;
const server = mode === 'pipe' ? spawn(process.execPath, [join(import.meta.dirname, 'fake-pipe.mjs'), pipeName], { stdio: ['pipe', 'inherit', 'inherit'] }) : null;
const pipe = async world => { server.stdin.write(JSON.stringify(world) + '\n'); await sleep(100); };
const app = spawn(exe, mode === 'hidden' ? ['--hidden'] : [], { env: { ...process.env, ...(server ? { HOMEVPN_DEV_PIPE: pipeName } : {}), ...(mode === 'real' ? {} : { HOMEVPN_QUIET_TOASTS: '1' }), WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS: '--remote-debugging-port=9333' }, stdio: 'ignore' });
app.on('exit', () => { exited = true; });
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
const state = () => evaluate(`(() => { const text = s => document.querySelector(s)?.textContent ?? ''; return text('h1') + ' | ' + text('.net') + ' | ' + [...document.querySelectorAll('button.btn')].map(b => b.textContent + (b.getAttribute('aria-disabled') ? '(막힘)' : '') + (b.getAttribute('aria-busy') ? '(진행)' : '')).join(', ') + (document.querySelector('[role=dialog]') ? ' | 확인 창: ' + text('[role=dialog] h2, [role=dialog] b').slice(0, 30) + ' / ' + text('[role=dialog] p').slice(0, 40) : '') + (document.querySelector('[role=alert]') ? ' | 실패 상자: ' + text('[role=alert]') : '') + ' | 초점: ' + (document.activeElement === document.body ? '없음' : document.activeElement?.getAttribute('aria-label') ?? document.activeElement?.textContent?.slice(0, 20) ?? ''); })()`);
const click = async label => { const found = await evaluate(`(() => { const b = [...document.querySelectorAll('button')].find(b => (b.getAttribute('aria-label') ?? b.textContent) === ${JSON.stringify(label)}); if (!b) return 'not found'; if (b.getAttribute('aria-disabled')) return 'disabled'; b.click(); return 'clicked'; })()`); console.log(`\n>> 누름 "${label}": ${found}`); };
const watch = async (seconds, step = 500) => { let last; for (let t = 0; t < seconds * 1000; t += step) { const now = await state(); if (now !== last) console.log(`  ${(t / 1000).toFixed(1)}s  ${now}`); last = now; await sleep(step); } };
const fake = lines => { writeFileSync(fakeFile, lines.join('\n')); console.log(`\n-- 가짜: ${lines.join('; ')}`); };
try {
  if (mode === 'hidden') {
    // 창 없이 뜬 앱(Windows 시작 시 실행과 같은 모습): 창이 숨어 있어도 조회가 돌고 알림이 나가는지를 기록으로 본다.
    // 창이 실제로 숨어 있는지는 이 길로 알 수 없다(숨은 창도 visible로 답한다). 화면에서 본다.
    await watch(2);
    fake(['state connected']); await watch(6);
    fake(['state blocked', 'wait on']); await watch(6);
    fake(['wait off']); await watch(6);
    fake(['next direct', 'state recovering']); await watch(6);
    fake(['state connected']); await watch(6);
    fake(['rules off']); await watch(6);
    fake(['rules on', 'state off']); await watch(6);
    fake(['state lost']); await watch(6);
    fake(['state off', 'service stopped']); await watch(14);
    fake(['service ok', 'tray HomeVPN 열기']); await watch(4);
    throw 'done';
  }
  if (mode === 'real') {
    const shell = command => { try { return execSync(command, { encoding: 'utf8', stdio: ['ignore', 'pipe', 'ignore'] }).trim(); } catch { return '없음'; } };
    const runValue = () => console.log('  Run 값: ' + shell('reg query HKCU\\Software\\Microsoft\\Windows\\CurrentVersion\\Run /v HomeVPN.Dev').split('\n').pop().trim());
    const windowShown = () => console.log('  창 핸들(창이 숨으면 다른 값이 된다): ' + shell(`powershell -NoProfile -Command "(Get-Process -Id ${app.pid}).MainWindowHandle"`));
    const toggle = async () => { await click('Windows 시작 시 실행'); await sleep(1500); console.log('  스위치: ' + await evaluate(`document.querySelector('.switch')?.getAttribute('aria-checked') + ' / ' + (document.querySelector('.setrow .failed')?.textContent ?? '실패 줄 없음')`)); runValue(); };
    await watch(2);
    console.log('  앱 ID: ' + shell('reg query HKCU\\Software\\Classes\\AppUserModelId\\HomeVPN.Dev').replace(/\s+/g, ' '));
    await click('설정'); await sleep(500);
    runValue(); await toggle(); await toggle();
    await click('뒤로'); await watch(1);
    windowShown();
    fake(['tray (창 닫기)']); await sleep(4000); windowShown();
    fake(['state connected']); await sleep(7000);
    fake(['state blocked']); await sleep(9000);
    fake(['next direct', 'state connected']); await sleep(9000);
    fake(['rules off']); await sleep(9000);
    // 두 번째 실행: 첫 창을 앞으로 가져오고 스스로 끝나야 한다.
    const second = spawn(exe, [], { stdio: 'ignore' });
    const code = await new Promise(resolve => second.on('exit', resolve));
    await sleep(1500);
    console.log(`\n두 번째 실행의 종료 코드: ${code}`); windowShown();
    console.log('  같은 이름의 프로세스: ' + shell('tasklist /FI "IMAGENAME eq homevpn-app.exe" /NH').split('\n').length);
    throw 'done';
  }
  if (mode === 'pipe') {
    console.log('창 제목: ' + pages[0].title + ' (창 틀의 제목은 화면에서 본다)');
    await watch(3);
    await click('집으로 연결'); await watch(7, 250);
    await pipe({ strange: true }); await watch(6);
    await pipe({ strange: false, mute: 'disconnect', leave: 4000 });
    await click('연결 해제'); await watch(9, 250);
    await pipe({ leave: 1000, drop: 'connect' });
    await click('집으로 연결'); await watch(4, 250);
    await pipe({ slow: { status: 15000 } }); await watch(30, 1000);
    await pipe({ slow: {}, garbage: 'status' }); await watch(8);
    await pipe({ config: 'bad_config', state: 'CONNECTED', exit: 'home', killswitch: true }); await watch(7);
    await click('보호 없이 인터넷 쓰기…'); await watch(1);
    await click('해제하고 쓰기'); await watch(5, 250);
    await pipe({ config: null, next: 'BLOCKED', start: 6000 }); await watch(6);
    await click('집으로 연결'); await watch(3, 250);
    // 서비스가 답하지만 상태를 주지 못함(명세 15.16절): 종류 없는 status 실패.
    await watch(8);
    await pipe({ unstated: '차단을 확인하지 못함', mute: 'disconnect' }); await watch(7);
    await click('보호 없이 인터넷 쓰기…'); await watch(1);
    await click('해제하고 쓰기'); await watch(6, 250);
    throw 'done';
  }
  if (mode === 'noconfig') {
    // 서비스가 설정 파일을 읽지 못할 때의 네 조합과, 출구를 모르는 채 보호되지 않음(명세 15.15절, 15.13절).
    await watch(2);
    fake(['config missing']); await watch(6);
    fake(['rules on']); await watch(6);
    fake(['config ok', 'state connected']); await watch(6);
    fake(['config unreadable']); await watch(6);
    await click('보호 없이 인터넷 쓰기…'); await watch(1);
    await click('그대로 두기'); await watch(1);
    fake(['rules off']); await watch(6);
    await click('연결 해제'); await watch(5, 250);
    fake(['config ok', 'state lost', 'rules off']); await watch(6);
    await click('해제 후 다시 연결'); await watch(6, 250);
    // 서비스가 답하지만 상태를 주지 못함(명세 15.16절). 해제가 실패하면 상자, 되면 꺼짐.
    fake(['state connected']); await watch(6);
    fake(['config unstated', 'fail disconnect']); await watch(7);
    await click('보호 없이 인터넷 쓰기…'); await watch(1);
    await click('해제하고 쓰기'); await watch(4, 250);
    await click('보호 없이 인터넷 쓰기…'); await watch(1);
    await click('해제하고 쓰기'); await watch(2, 250);
    fake(['config ok']); await watch(4);
    throw 'done';
  }
  if (mode === 'unseen') {
    // 앱을 켰더니 서비스가 연결을 시작하는 중(본 것 없는 pending: connect, 명세 15.10절의 4).
    await watch(13);
    await click('연결 취소…'); await watch(1);
    console.log('  확인 창의 글: ' + await evaluate(`document.querySelector('[role=dialog]')?.textContent`));
    await click((await evaluate(`[...document.querySelectorAll('[role=dialog] button')].map(b => b.textContent).join('|')`)).split('|')[0]); await watch(5, 250);
    throw 'done';
  }
  if (mode === 'lost') {
    // 답을 받지 못한 명령(명세 15.12절): 상태가 누르기 전과 같으면 상자, 뒤늦게 꺼지면 알림.
    await watch(2);
    fake(['lose connect']); await watch(1);
    await click('집으로 연결'); await watch(4, 250);
    await click('집으로 연결'); await watch(6);
    fake(['lose disconnect']); await watch(1);
    await click('연결 해제'); await watch(4, 250);
    fake(['state off']); await watch(7);
    // 서비스가 연결을 시작하는 중(pending: connect)에도 해제를 보낼 수 있다.
    fake(['state blocked']); await watch(7);
    // 차단됨의 조회는 5초마다다. 앱이 pending: connect를 본 뒤에 누른다(그 전에 누르면 seen이 BLOCKED라 거부된다).
    fake(['pending connect']); await watch(6);
    await click('보호 없이 인터넷 쓰기…'); await watch(1);
    await click('해제하고 쓰기'); await watch(5, 250);
    // 연결의 시작이 10초 넘게 이어지면 꺼짐 화면에 늦은 취소 버튼이 나온다(명세 15.10절의 4).
    fake(['state off']); await watch(6);
    fake(['pending long']); await watch(17);
    await click('연결 취소'); await watch(6, 500);
    // 맡긴 취소가 끝났는데 조회가 해제하는 중을 한 번도 보지 못한 경우. 꺼짐의 연결 버튼이 살아 있어야 한다.
    fake(['leave instant', 'pending long']); await watch(17);
    await click('연결 취소'); await watch(6, 500);
    await click('집으로 연결'); await watch(6, 500);
    // 답 없이 끊긴 해제 뒤 서비스가 죽었다 돌아와 그대로 연결됨이면, 돌아온 때 상자가 뜬다(명세 15.12절 797행).
    fake(['leave fast', 'lose disconnect']); await watch(6);
    await click('연결 해제'); await sleep(250);
    fake(['service stopped']); await watch(8);
    // 돌아오게 하는 "서비스 시작"을 눌러도 미뤄 둔 판정이 버려지지 않는다.
    await click('서비스 시작'); await watch(6);
    // 보내지 못한 해제도 같다.
    await click('닫기'); await watch(1);
    fake(['service stopped']); await sleep(100);
    await click('연결 해제'); await watch(8);
    fake(['service ok']); await watch(6);
    throw 'done';
  }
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
  // 해제는 되고 이어 보낸 연결이 거부된다. 상자는 해제가 끝났다고 말한다.
  fake(['state connected', 'rules off', 'fail connect']); await watch(7);
  await click('해제 후 다시 연결'); await watch(9, 250);
  fake(['state connected', 'rules off', 'leave never']); await watch(7);
  await click('해제 후 다시 연결'); await watch(3);
  fake(['service stopped']); await watch(7);
  fake(['service ok', 'leave fast', 'state off']); await watch(7);
  fake(['pending connect']); await watch(8);
  // 트레이: 메뉴의 항목을 누른 것과 같은 길을 타는 가짜 명령으로 본다. 실제 메뉴와 아이콘은 화면에서 봐야 한다.
  fake(['pending off', 'state connected']); await watch(7);
  fake(['tray 연결 해제…']); await watch(3);
  await click('계속 연결'); await watch(1);
  fake(['tray 앱 끝내기(연결은 유지됨)…']); await watch(3);
  fake(['state blocked']); await watch(7);
  await click('계속 켜 두기'); await watch(1);
  fake(['next direct', 'tray 우리 집으로 다시 연결']); await watch(8);
  fake(['state off']); await watch(7);
  fake(['tray 앱 끝내기']); await sleep(4000);
  console.log(`\n앱이 끝났는가: ${exited}`);
} catch (stop) {
  if (stop !== 'done') throw stop;
} finally {
  app.kill(); socket.close(); server?.kill();
  // 앱은 켜질 때 알림에 보일 이름을 사용자 레지스트리에 적는다. 이 PC에 손대지 않는 방식에서는 도로 지운다.
  if (mode !== 'real' && !hadRun) execSync(`"${exe}" --forget`);
  // 디버그 빌드가 남긴 알림 기록(시각, 종류, 제목). 실제 알림은 HOMEVPN_QUIET_TOASTS로 띄우지 않았다.
  console.log('\n알림 기록:\n' + (existsSync(toastLog) ? readFileSync(toastLog, 'utf8') : '(없음)'));
}
