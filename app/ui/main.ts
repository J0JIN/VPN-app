// 받은 화면 값(View)을 그리기만 한다. 문구와 판정은 src-tauri/src/view.rs에 있고 여기에는 두지 않는다.
// View의 문자열(출구 이름, 서비스가 준 문장 포함)은 모두 글자로만 넣는다(textContent). HTML로 넣지 않는다.

interface Span { text: string; bold: boolean }
interface Action { label: string; act: string; argument: string | null; name: string | null; kind: string; disabled: boolean; focus: boolean }
interface Guide { action: Action; failed: string | null }
interface Notice { title: string | null; text: string; steps: string[]; detail: string | null; action: Action | null; guide: Guide | null }
interface Toggle { act: string; on: boolean; failed: string | null }
interface Row { label: string; value: string; muted: boolean; toggle: Toggle | null; guide: Guide | null }
interface Card { icon: string; name: string; description: string; action: Action }
interface Sheet { label: string; title: string; text: Span[]; actions: Action[] }
interface RouteNode { icon: string; label: string; note: string; exit: boolean; via: boolean }
interface Section { title: string; rows: Row[]; caption: string | null }
interface View {
  key: string;
  tone: string;
  icon: string;
  title: string;
  sub: Span[];
  sub_detail: string | null;
  band: string;
  band_icon: string;
  band_short: string;
  guide: Guide | null;
  firewall: Notice | null;
  failure: Notice | null;
  todo: Notice | null;
  rows: Row[];
  note: string | null;
  detail_link: Action | null;
  cards: { title: string; items: Card[]; caption: string | null } | null;
  exit_row: { icon: string; title: string; description: string; pick: Action | null } | null;
  actions: Action[];
  hint: string | null;
  busy: { act: string; argument: string | null; waiting: boolean } | null;
  sheets: { pick: Sheet | null; release: Sheet | null; cancel: Sheet | null; quit: Sheet };
  detail: {
    route: { label: string; nodes: RouteNode[]; links: { kind: string; mark: string }[] } | null;
    route_note: string | null;
    caption: string | null;
    sections: Section[];
  };
  settings: Section[];
  labels: { settings: string; detail: string; back: string; more: string; steps_lead: string; plain_quote: string; waiting: string };
}

declare global {
  interface Window {
    __TAURI__: {
      core: { invoke<T>(command: string, args?: Record<string, unknown>): Promise<T> };
      event: { listen<T>(name: string, handler: (event: { payload: T }) => void): Promise<unknown> };
    };
  }
}

// 24 x 24 선 아이콘. 이 파일의 고정 값이고 View의 문자열이 아니다.
const ICONS: Record<string, string> = {
  check: '<path d="M12 3l7 3v5c0 4.6-3 8-7 10-4-2-7-5.4-7-10V6z"/><path d="M8.8 12l2.3 2.3 4.3-4.6"/>',
  off: '<path d="M12 3l7 3v5c0 4.6-3 8-7 10-4-2-7-5.4-7-10V6z" stroke-dasharray="2.5 3"/>',
  stop: '<path d="M12 3l7 3v5c0 4.6-3 8-7 10-4-2-7-5.4-7-10V6z"/><path d="M8.5 11.5h7"/>',
  spin: '<circle cx="12" cy="12" r="8" opacity=".25"/><path class="spin" d="M12 4a8 8 0 0 1 8 8"/>',
  warn: '<path d="M12 4l9 16H3z"/><path d="M12 10v4.5M12 17.3v.2"/>',
  ask: '<circle cx="12" cy="12" r="9"/><path d="M9.5 9.5a2.5 2.5 0 1 1 3.6 2.2c-.8.5-1.1 1-1.1 1.8M12 16.8v.2"/>',
  gear: '<circle cx="12" cy="12" r="3"/><path d="M12 3v3M12 18v3M3 12h3M18 12h3M5.6 5.6l2.1 2.1M16.3 16.3l2.1 2.1M5.6 18.4l2.1-2.1M16.3 7.7l2.1-2.1"/>',
  home: '<path d="M4 11l8-7 8 7v9h-5v-6H9v6H4z"/>',
  server: '<rect x="4" y="4" width="16" height="7" rx="1.5"/><rect x="4" y="13" width="16" height="7" rx="1.5"/><path d="M7.5 7.5h.1M7.5 16.5h.1"/>',
  pc: '<rect x="4" y="5" width="16" height="11" rx="1.5"/><path d="M2.5 19.5h19"/>',
  globe: '<circle cx="12" cy="12" r="9"/><path d="M3 12h18M12 3c3 3.2 3 14.8 0 18M12 3c-3 3.2-3 14.8 0 18"/>',
  relay: '<path d="M4 12h5M15 12h5M17 9l3 3-3 3"/><circle cx="12" cy="12" r="2.5"/>',
  back: '<path d="M14 6l-6 6 6 6"/>',
  wifi: '<path d="M3.5 9.5a12.5 12.5 0 0 1 17 0M6.5 13a8 8 0 0 1 11 0M9.5 16.3a3.6 3.6 0 0 1 5 0M12 19.5v.1"/>',
};

// 버튼에 붙이는 속성과 누름 처리가 읽는 속성을 같은 이름으로 묶는다.
const ACT = 'data-act';
const ARGUMENT = 'data-argument';

function pressed(node: Element): [string, string] {
  return [node.getAttribute(ACT) ?? '', node.getAttribute(ARGUMENT) ?? ''];
}

type Child = Node | string | null | false;
type Attributes = Record<string, string | boolean | null>;

function element(tag: string, attributes: Attributes = {}, ...children: Child[]): HTMLElement {
  const node = document.createElement(tag);
  for (const [name, value] of Object.entries(attributes)) {
    if (value === true) node.setAttribute(name, '');
    else if (value !== false && value !== null) node.setAttribute(name, value);
  }
  for (const child of children) {
    if (child !== null && child !== false) node.append(child);
  }
  return node;
}

function icon(name: string, size: number): Node {
  const holder = document.createElement('span');
  holder.innerHTML = `<svg class="ic" width="${size}" height="${size}" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.7" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true">${Object.hasOwn(ICONS, name) ? ICONS[name] : ''}</svg>`;
  return holder.firstChild!;
}

const app = document.getElementById('app')!;
let view: View;
let screen: 'main' | 'detail' | 'settings' = 'main';
let sheet: 'pick' | 'release' | 'cancel' | 'quit' | null = null;
// 겹친 창을 연 버튼. 닫히면 초점을 그 버튼으로 되돌린다.
let opener: [string, string] | null = null;

function spans(parts: Span[]): (Node | string)[] {
  return parts.flatMap(part => (part.bold ? [element('b', {}, part.text)] : quoted(part.text)));
}

// 따옴표로 가리키는 버튼 이름은 따옴표 없이 굵게 그리고 줄 끝에서 갈리지 않게 한다. 버튼이 아닌 것의 따옴표는 둔다.
function quoted(text: string): (Node | string)[] {
  return text
    .split(/("[^"]+")/)
    .map((part, index) => (index % 2 && part !== view.labels.plain_quote ? element('span', { class: 'nw' }, part.slice(1, -1)) : part));
}

// 번호 목록이 있으면 그 아래에 서비스의 글을 한 문단으로 둔다.
function details(text: string | null, steps: string[] = []): Node | null {
  if (text === null && steps.length === 0) return null;
  const summary = element('summary', {}, view.labels.more);
  const node = element(
    'details',
    {},
    summary,
    steps.length > 0 && element('p', {}, view.labels.steps_lead),
    steps.length > 0 && element('ol', {}, ...steps.map(step => element('li', {}, ...quoted(step)))),
    steps.length > 0 && text !== null ? element('p', {}, text) : text,
  );
  // 사용자가 펼친 때에만 펼친 글이 보이게 스크롤한다. 다시 그리며 펼침을 되살릴 때는 읽던 자리를 움직이지 않는다.
  // 가운데 영역보다 길면 "자세히" 줄이 위에 오게 해 처음부터 읽게 한다.
  summary.addEventListener('click', () =>
    requestAnimationFrame(() => {
      const scroller = node.closest('.page, .body');
      if (node.hasAttribute('open') && scroller) node.scrollIntoView({ block: node.offsetHeight > scroller.clientHeight ? 'start' : 'nearest' });
    }),
  );
  return node;
}

function isBusy(action: Action): boolean {
  return view.busy !== null && view.busy.act === action.act && view.busy.argument === action.argument;
}

function button(action: Action, extra = ''): HTMLElement {
  const busy = isBusy(action);
  return element(
    'button',
    {
      class: `btn ${action.kind} ${extra}`.trim(),
      [ACT]: action.act,
      [ARGUMENT]: action.argument,
      'aria-label': action.name,
      'data-focus': action.focus,
      'aria-busy': busy ? 'true' : null,
      // 막을지는 화면 값이 정한다. disabled를 쓰면 초점을 잃으므로 탭 순서에 남기고 누름만 무시한다.
      'aria-disabled': action.disabled ? 'true' : null,
    },
    busy && icon('spin', 16),
    action.label,
  );
}

function failedLine(text: string | null | undefined): Node | null {
  return text ? element('small', { class: 'failed', role: 'alert' }, text) : null;
}

function guideLink(guide: Guide | null): Node | null {
  return guide && element('div', { class: 'guide' }, button(guide.action, 'more'), failedLine(guide.failed));
}

function notice(kind: string, content: Notice, alert = false): HTMLElement {
  const text = element('span', {}, ...quoted(content.text), guideLink(content.guide), details(content.detail, content.steps));
  const box = element(
    'div',
    { class: `reason ${kind}`, role: alert ? 'alert' : null },
    content.action ? element('div', {}, content.title && element('b', {}, content.title), text) : null,
    content.action ? button(content.action) : null,
  );
  if (!content.action) box.append(...(content.title ? [element('b', {}, content.title)] : []), text);
  return box;
}

function table(rows: Row[]): Node | null {
  if (rows.length === 0) return null;
  return element(
    'dl',
    { class: 'kv' },
    ...rows.flatMap(row => [element('dt', {}, row.label), element('dd', { class: row.muted ? 'na' : null }, row.value)]),
  );
}

function mainScreen(): HTMLElement[] {
  const cards =
    view.cards &&
    element(
      'div',
      { class: 'pickcards' },
      element('h3', {}, view.cards.title),
      ...view.cards.items.map(card =>
        element(
          'div',
          { class: 'pick' },
          icon(card.icon, 20),
          element('div', {}, element('b', {}, card.name), element('small', {}, card.description)),
          button(card.action),
        ),
      ),
      view.cards.caption && element('p', { class: 'cap' }, view.cards.caption),
    );
  const exitRow =
    view.exit_row &&
    element(
      'div',
      { class: 'exitrow' },
      icon(view.exit_row.icon, 20),
      element('div', {}, element('b', {}, view.exit_row.title), element('small', {}, view.exit_row.description)),
      view.exit_row.pick && button(view.exit_row.pick),
    );
  const waiting = view.busy?.waiting ? element('small', { class: 'hint' }, view.labels.waiting) : null;
  const hasFooter = exitRow || view.actions.length > 0 || view.hint || waiting;
  return [
    element(
      'header',
      { class: 'end' },
      element('button', { class: 'icb', title: view.labels.settings, 'aria-label': view.labels.settings, [ACT]: 'openSettings' }, icon('gear', 18)),
    ),
    element(
      'div',
      { class: `hero t-${view.tone}`, 'aria-live': 'polite' },
      // 실패 상자가 뜬 동안에는 큰 아이콘을 접어 상자의 글이 가려지지 않게 한다. 띠에 같은 뜻의 아이콘이 있다.
      !view.failure && element('span', { class: 'badge' }, icon(view.icon, 26)),
      element('h1', { tabindex: '-1' }, view.title),
      element('p', {}, ...spans(view.sub), details(view.sub_detail)),
    ),
    element(
      'div',
      { class: 'body' },
      element('div', { class: `net t-${view.tone}` }, icon(view.band_icon, 18), element('span', {}, view.band)),
      guideLink(view.guide),
      view.firewall && notice(view.firewall.action ? 't-info note' : 't-info', view.firewall),
      view.failure && notice('t-bad', view.failure, true),
      view.todo && notice(`todo t-${view.tone}`, view.todo),
      table(view.rows),
      view.note && element('p', { class: 'cap' }, view.note),
      view.detail_link && button(view.detail_link, 'more'),
      cards,
    ),
    hasFooter
      ? element(
          'footer',
          {},
          exitRow,
          element('div', { class: 'actcol' }, ...view.actions.map(action => button(action)), view.hint && element('small', { class: 'hint' }, view.hint), waiting),
        )
      : element('footer', {}),
  ];
}

// 메인이 아닌 화면에서도 지금 상태가 보이게 한다. 누르면 메인으로 간다.
function pageHead(title: string): HTMLElement[] {
  return [
    element(
      'header',
      {},
      element('button', { class: 'icb', 'aria-label': view.labels.back, [ACT]: 'back' }, icon('back', 18)),
      element('b', {}, title),
    ),
    element(
      'button',
      { class: `mini t-${view.tone}`, [ACT]: 'home', 'aria-live': 'polite' },
      icon(view.icon, 16),
      element('span', {}, view.title),
      element('small', {}, view.band_short),
    ),
  ];
}

function sections(list: Section[], settings: boolean): Node[] {
  return list.flatMap(section => [
    element('h3', {}, section.title),
    ...(settings
      ? section.rows.map(row =>
          element(
            'div',
            { class: 'setrow' },
            element('div', {}, element('b', {}, row.label), element('small', {}, row.value), failedLine(row.toggle?.failed ?? row.guide?.failed)),
            row.toggle ? element('button', { class: 'switch', role: 'switch', 'aria-checked': String(row.toggle.on), 'aria-label': row.label, [ACT]: row.toggle.act }, element('i')) : null,
            row.guide && button(row.guide.action),
          ),
        )
      : [table(section.rows)]),
    section.caption && element('p', { class: 'cap' }, section.caption),
  ]).filter((node): node is HTMLElement => node !== null && node !== '');
}

function detailScreen(): HTMLElement[] {
  const route = view.detail.route;
  const drawing =
    route &&
    element(
      'div',
      { class: 'route', role: 'img', 'aria-label': route.label },
      ...route.nodes.flatMap((node, index) => {
        const link = route.links[index];
        return [
          element(
            'div',
            { class: `node${node.exit ? ' exit' : ''}${node.via ? ' via' : ''}` },
            element('div', { class: 'dot' }, icon(node.icon, 18)),
            element('span', {}, node.label, node.note !== '' && element('small', {}, node.note)),
          ),
          link ? element('div', { class: `link ${link.kind}` }, element('i'), link.mark !== '' && element('b', {}, link.mark)) : null,
        ];
      }),
    );
  return [
    ...pageHead(view.labels.detail),
    element(
      'div',
      { class: 'page' },
      drawing,
      view.detail.route_note !== null && element('p', { class: 'cap' }, view.detail.route_note),
      view.detail.caption !== null && element('p', { class: 'cap' }, view.detail.caption),
      ...sections(view.detail.sections, false),
    ),
  ];
}

function settingsScreen(): HTMLElement[] {
  return [...pageHead(view.labels.settings), element('div', { class: 'page' }, ...sections(view.settings, true))];
}

function sheetNode(content: Sheet): HTMLElement {
  return element(
    'div',
    { class: 'scrim' },
    element(
      'div',
      { class: 'sheet', role: 'dialog', 'aria-modal': 'true', 'aria-label': content.label },
      element('h2', {}, content.title),
      element('p', {}, ...spans(content.text)),
      element('div', { class: 'acts' }, ...content.actions.map(action => button(action))),
    ),
  );
}

function find(act: string, argument: string): HTMLElement | undefined {
  return [...app.querySelectorAll<HTMLElement>(`[${ACT}]`)].find(node => {
    const [nodeAct, nodeArgument] = pressed(node);
    return nodeAct === act && nodeArgument === argument;
  });
}

function render(): void {
  // 다시 그리면 초점과 스크롤 위치가 사라진다. 그리기 전의 것을 기억했다가 같은 버튼으로 되돌린다.
  const focused = document.activeElement instanceof HTMLElement && app.contains(document.activeElement) ? document.activeElement : null;
  const key = focused?.hasAttribute(ACT) ? pressed(focused) : null;
  const onTitle = focused?.tagName === 'H1';
  const scroll = app.querySelector('.page, .body')?.scrollTop ?? 0;
  // 상자가 둘이면 순서가 바뀐다. 펼친 "자세히"는 그것이 든 상자의 제목과 접힌 글로 기억한다.
  // 다른 글의 상자로 바뀌면 접힌 채 나온다. 설명서를 열지 못해 붙은 줄로는 접히지 않는다.
  const holder = (node: Element) => {
    const box = node.closest('.reason');
    const guide = box?.querySelector('.guide')?.textContent ?? '';
    return box ? box.textContent!.replace(node.textContent!, '').replace(guide, '') : '';
  };
  const opened = new Set([...app.querySelectorAll('details[open]')].map(holder));
  const onSummary = focused?.tagName === 'SUMMARY' ? holder(focused.parentElement!) : null;
  const open = sheet && view.sheets[sheet];
  const content = screen === 'detail' ? detailScreen() : screen === 'settings' ? settingsScreen() : mainScreen();
  // 겹친 창이 열려 있으면 뒤의 내용은 초점도 낭독도 받지 않는다.
  app.replaceChildren(element('div', { class: 'win' }, element('div', { class: 'screen', inert: !!open }, ...content), open ? sheetNode(open) : null));
  const scroller = app.querySelector('.page, .body');
  // 펼쳐 둔 "자세히"가 다시 그릴 때마다 접히지 않게 한다.
  app.querySelectorAll('details').forEach(node => (node.open = opened.has(holder(node))));
  // 높이가 정해진 뒤에 스크롤 위치를 되돌린다.
  if (scroller) scroller.scrollTop = scroll;
  const dialog = app.querySelector<HTMLElement>('.sheet');
  const same = key && find(...key);
  const target = dialog
    ? (same && dialog.contains(same) ? same : dialog.querySelector<HTMLElement>('[data-focus]') ?? dialog.querySelector('button'))
    : key || onTitle
      ? // 누른 버튼이 없어졌으면 그 화면의 첫 주 버튼, 없으면 제목. 제목에 가 있던 초점도 주 버튼이 생기면 그리로 간다.
        (same || null) ?? app.querySelector<HTMLElement>('.btn.pri:not([aria-disabled])') ?? app.querySelector<HTMLElement>('h1') ?? app.querySelector('button')
      : // "자세히" 줄의 초점은 같은 상자가 다시 그려지면 그 줄로 되돌린다.
        [...app.querySelectorAll('details')].find(node => holder(node) === onSummary)?.querySelector('summary');
  target?.focus({ preventScroll: true });
}

function command(name: string, argument: string | null): void {
  void window.__TAURI__.core.invoke('act', { name, argument });
}

function run(act: string, argument: string, opening = false): void {
  if (view.busy && view.busy.act === act && (view.busy.argument ?? '') === argument) return;
  const hadSheet = sheet !== null;
  const from = screen;
  let local = true;
  switch (act) {
    case 'openSettings': screen = 'settings'; break;
    case 'openDetail': screen = 'detail'; break;
    case 'back':
    case 'home': screen = 'main'; break;
    case 'openPicker': sheet = 'pick'; break;
    case 'askRelease': sheet = 'release'; break;
    case 'askCancel': sheet = 'cancel'; break;
    case 'askQuit': sheet = 'quit'; break;
    case 'closeSheet': sheet = null; break;
    default:
      local = false;
      sheet = null;
      command(act, argument === '' ? null : argument);
  }
  if (screen !== from) void window.__TAURI__.core.invoke('screen', { main: screen === 'main' });
  // 실패 상자는 다음 조작에 사라진다. 화면 안에서 끝나는 조작도 알린다.
  // 창을 여는 것(알림의 버튼, 트레이)은 조작이 아니다. 상자는 열어 볼 때까지 남는다(명세 15.12절).
  if (local && view.failure && !opening) command('touch', null);
  if (!hadSheet && sheet !== null) opener = [act, argument];
  // 설명서를 열 때는 화면이 그대로다. 다시 그리면 남아 있는 실패 상자를 화면 낭독기가 또 읽는다.
  if (act !== 'openGuide') render();
  const target =
    hadSheet && sheet === null && opener
      ? find(...opener)
      : act === 'back'
        ? find(from === 'detail' ? 'openDetail' : 'openSettings', '')
        : undefined;
  target?.focus({ preventScroll: true });
  if (sheet === null) opener = null;
}

let started = false;

function update(next: View): void {
  started = true;
  // 서비스가 알린 상태가 바뀌면 열려 있던 확인 창을 닫는다. 바뀐 상태 위에서 옛 질문에 답하게 두지 않는다.
  // 끝내기 확인은 닫지 않고 본문만 바뀐다.
  if (view && next.key !== view.key && sheet !== 'quit') {
    sheet = null;
    opener = null;
  }
  view = next;
  if (sheet && !view.sheets[sheet]) sheet = null;
  render();
}

document.addEventListener('click', event => {
  const target = (event.target as Element).closest(`[${ACT}]`);
  if (target && target.getAttribute('aria-disabled') !== 'true') run(...pressed(target));
});

document.addEventListener('keydown', event => {
  const dialog = app.querySelector('.sheet');
  if (event.key === 'Escape') {
    if (sheet !== null) run('closeSheet', '');
    else if (screen !== 'main') run('back', '');
    return;
  }
  // 겹친 창이 열려 있으면 Tab이 그 안에서만 돈다.
  if (event.key === 'Tab' && dialog) {
    const items = [...dialog.querySelectorAll<HTMLElement>('button:not([disabled])')];
    const index = items.indexOf(document.activeElement as HTMLElement);
    event.preventDefault();
    const next = index < 0 ? (event.shiftKey ? items.length - 1 : 0) : index + (event.shiftKey ? -1 : 1);
    items[(next + items.length) % items.length]?.focus();
  }
});

await window.__TAURI__.event.listen<View>('view', event => update(event.payload));
// 트레이나 알림에서 창을 열었다. 메인 화면으로 가서 그 확인 창을 띄운다("home"이면 메인 화면만).
let asked: string | null = null;
function ask(what: string): void {
  if (screen !== 'main') run('home', '', true);
  if (what !== 'home' && view.sheets[what === 'askQuit' ? 'quit' : 'release']) run(what, '');
}
await window.__TAURI__.event.listen<string>('ask', event => {
  // 첫 값을 받기 전이면 받은 뒤에 연다.
  if (started) ask(event.payload);
  else asked = event.payload;
});
const first = await window.__TAURI__.core.invoke<View>('current');
// 기다리는 사이에 더 새 값이 이벤트로 왔으면 그것을 둔다.
if (!started) update(first);
if (asked) ask(asked);
