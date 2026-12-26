// 가짜 서비스 파이프. 디버그 빌드(--features dev-pipe)의 전송과 줄 해석을 실제 서비스 없이 보는 손 검증용이다.
// 서비스 파이프 규격의 응답 모양만 흉내 낸다. 권한, 서버 확인, 동시 연결 제한(231), 실제 시간은 흉내 내지 않는다.
// 사용자 권한의 파이프 하나만 만든다. 의존성은 없다.
//
//   node tools/fake-pipe.mjs [파이프 이름]        기본 이름 HomeVPN-dev. 앱은 HOMEVPN_DEV_PIPE에 같은 이름을 준다.
//
// 조작: 표준 입력에 JSON 한 줄을 적으면 아래 world에 덮어쓴다. 예:
//   {"state":"CONNECTED","exit":"home","killswitch":true,"path":"relay"}
//   {"config":"no_config"}            설정 파일 없음(bad_config면 깨짐). null이면 정상
//   {"unstated":"차단을 확인하지 못함"} status가 종류 없는 실패로 답하고 해제는 seen을 대조하지 않는다. null이면 정상
//   {"next":"BLOCKED"}                다음 연결의 결과
//   {"drop":"disconnect"}             다음 그 명령은 읽고 나서 답 없이 끊는다(명령도 하지 않는다)
//   {"mute":"disconnect"}             다음 그 명령은 하되 답 없이 끊는다
//   {"slow":{"status":15000}}         그 명령의 답을 늦춘다(밀리초)
//   {"garbage":"status"}              다음 그 명령에 JSON이 아닌 줄을 준다
//   {"strange":true}                  모르는 필드, 모르는 종류의 출구, 모르는 kind를 섞는다
import { createServer } from 'node:net';
import { createInterface } from 'node:readline';

const name = process.argv[2] ?? 'HomeVPN-dev';
const world = {
  config: null, unstated: null, state: 'DISCONNECTED', exit: null, killswitch: false, path: null, awaiting: false, error: null,
  pending: null, next: 'CONNECTED', timeout: 15, start: 1000, connect: 3000, leave: 1000,
  drop: null, mute: null, slow: {}, garbage: null, strange: false,
};
const sleep = ms => new Promise(resolve => setTimeout(resolve, ms));
const log = text => console.log(`${new Date().toISOString().slice(11, 23)}  ${text}`);
const once = key => command => { if (world[key] !== command) return false; world[key] = null; return true; };
const [dropped, muted, garbled] = [once('drop'), once('mute'), once('garbage')];
const refuse = (error, kind = null) => ({ ok: false, error, kind: world.strange && kind === null ? 'new_kind' : kind });
const noConfig = () => ({ ...refuse(world.config === 'no_config' ? '설정 파일 없음' : '설정 해석 실패: exits.seoul.endpoint', world.config),
  killswitch_active: world.killswitch, connection_process: world.state !== 'DISCONNECTED' });

async function connect(request) {
  if (world.config) return noConfig();
  if (world.pending) return refuse('다른 명령을 처리하는 중', 'busy');
  if (!['DISCONNECTED', 'BLOCKED'].includes(world.state)) return refuse('이미 연결돼 있음');
  world.pending = { command: 'connect', exit: request.exit };
  await sleep(world.start);
  Object.assign(world, { pending: null, state: 'CONNECTING', exit: request.exit, killswitch: true, path: null, error: null });
  setTimeout(() => {
    if (world.state !== 'CONNECTING') return;
    Object.assign(world, world.next === 'CONNECTED' ? { state: 'CONNECTED', path: 'direct' } : { state: 'BLOCKED', error: '연결하지 못함' });
  }, world.connect);
  return { ok: true };
}

async function disconnect(request) {
  // 연결을 시작하는 중의 취소는 그 시작이 끝나기를 기다린다.
  while (world.pending?.command === 'connect') await sleep(100);
  if (world.pending) return refuse('해제하는 중', 'busy');
  if (!world.config && !world.unstated && request.seen !== world.state) return refuse('상태가 바뀌어 해제하지 않음', 'state_changed');
  world.pending = { command: 'disconnect' };
  await sleep(world.leave);
  Object.assign(world, { pending: null, unstated: null, state: 'DISCONNECTED', exit: null, killswitch: false, path: null, error: null, awaiting: false });
  return { ok: true, seen_checked: !world.config };
}

function status() {
  if (world.pending) return { ok: true, pending: world.pending, status: null };
  if (world.unstated) return { ok: false, error: world.unstated, kind: null };
  if (world.config) return noConfig();
  return { ok: true, pending: null, ...(world.strange ? { new_field: [1, 2] } : {}), status: {
    state: world.state, exit: world.exit, killswitch_active: world.killswitch, path: world.path, endpoint: null,
    last_checked: world.state === 'CONNECTED' ? new Date().toISOString().slice(0, 19) + 'Z' : null, error: world.error,
    awaiting_recovery: world.awaiting, rtt_ms: null, jitter_ms: null, loss_percent: null,
    relay_bytes: world.path === 'relay' ? 1200 : null, ...(world.strange ? { new_field: 'x' } : {}) } };
}

function exits() {
  if (world.config) return refuse(noConfig().error, world.config);
  const list = [{ name: 'home', kind: 'home' }, { name: 'seoul', kind: 'cloud' }];
  return { ok: true, exits: world.strange ? [...list, { name: 'moon', kind: 'satellite' }] : list, connect_timeout_seconds: world.timeout };
}

createServer(socket => {
  let buffer = '';
  socket.on('error', () => {});
  socket.on('close', () => log('   연결이 닫힘'));
  socket.on('data', async chunk => {
    buffer += chunk;
    if (!buffer.includes('\n')) return;
    const line = buffer.slice(0, buffer.indexOf('\n'));
    buffer = '';
    log(`<- ${line}`);
    let request;
    try { request = JSON.parse(line); } catch { return socket.destroy(); }
    const command = request.command;
    if (dropped(command)) { log('   답 없이 끊음(명령도 하지 않음)'); return socket.destroy(); }
    const silent = muted(command);
    if (silent) { log('   답 없이 끊음(명령은 함)'); socket.destroy(); }
    const answer = command === 'status' ? status() : command === 'exits' ? exits()
      : command === 'connect' ? await connect(request) : command === 'disconnect' ? await disconnect(request) : refuse('모르는 명령');
    if (silent) return;
    if (world.slow[command]) await sleep(world.slow[command]);
    const text = garbled(command) ? '서비스가 아님' : JSON.stringify(answer);
    log(`-> ${text}`);
    socket.write(text + '\n');
  });
}).listen(`\\\\.\\pipe\\${name}`, () => log(`\\\\.\\pipe\\${name} 에서 기다림`));

createInterface({ input: process.stdin }).on('line', line => {
  try { Object.assign(world, JSON.parse(line)); log(`-- ${line}`); } catch { log(`-- 읽지 못한 조작: ${line}`); }
});
