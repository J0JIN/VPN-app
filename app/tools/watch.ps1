# 실제 서비스에 붙은 창의 값을 시각과 함께 찍고 버튼을 누른다. node가 없는 PC(가상 머신)용이고 손 검증에만 쓴다.
# press.mjs처럼 WebView2의 디버그 포트로 붙는다. 통과와 실패를 판정하지 않는다. 찍힌 흐름을 사람이 읽는다.
# "자세히" 안의 글(주소가 들어갈 수 있다)은 찍지 않는다.
#
# 앱은 로그인한 사용자의 세션에서 이 환경 변수와 함께 띄운다:
#   WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS=--remote-debugging-port=9333
# 그 뒤:
#   watch.ps1 -Seconds 30                 화면이 바뀔 때마다 한 줄
#   watch.ps1 -Press '집으로 연결' -Seconds 90    버튼을 누르고 본다(aria-label이 있으면 그것, 없으면 글이 같은 버튼)
#   watch.ps1 -Press '연결 취소' -WaitForButton -Seconds 30   그 버튼이 나올 때까지 보다가 나오면 누른다
#   watch.ps1 -Open click -Seconds 5    맨 위 상자의 "자세히"를 펼치고(click, enter, space) 번호 항목과 스크롤을 한 줄로 찍는다
#   watch.ps1 -Ask home -Seconds 10       알림의 버튼을 누른 때 앱이 페이지에 보내는 신호(ask)를 대신 보낸다(창을 띄우지는 않는다)
param([int]$Seconds = 30, [string]$Press, [string]$Ask, [switch]$WaitForButton, [ValidateSet('click', 'enter', 'space')][string]$Open, [int]$Port = 9333, [int]$StepMilliseconds = 250)
$ErrorActionPreference = 'Stop'
[Console]::OutputEncoding = [Text.Encoding]::UTF8

# 괄호: PowerShell 5.1의 Invoke-RestMethod는 배열을 풀지 않고 넘겨 Where-Object가 통째로 걸러 낸다.
$page = (Invoke-RestMethod "http://127.0.0.1:$Port/json") | Where-Object type -eq 'page' | Select-Object -First 1
$socket = New-Object Net.WebSockets.ClientWebSocket
$none = [Threading.CancellationToken]::None
$socket.ConnectAsync([Uri]$page.webSocketDebuggerUrl, $none).Wait()
$asked = 0

function Send-Page([string]$Method, [hashtable]$Parameters) {
    $script:asked++
    $request = @{ id = $script:asked; method = $Method; params = $Parameters } | ConvertTo-Json -Depth 4 -Compress
    $bytes = [Text.Encoding]::UTF8.GetBytes($request)
    $socket.SendAsync((New-Object ArraySegment[byte] (, $bytes)), 'Text', $true, $none).Wait()
    $buffer = New-Object byte[] 65536
    do {
        $message = New-Object IO.MemoryStream
        do {
            $received = $socket.ReceiveAsync((New-Object ArraySegment[byte] (, $buffer)), $none).Result
            $message.Write($buffer, 0, $received.Count)
        } until ($received.EndOfMessage)
        $answer = [Text.Encoding]::UTF8.GetString($message.ToArray()) | ConvertFrom-Json
    } until ($answer.id -eq $script:asked)
    $answer.result
}

function Invoke-Page([string]$Expression, [switch]$Await) {
    (Send-Page 'Runtime.evaluate' @{ expression = $Expression; returnByValue = $true; awaitPromise = [bool]$Await }).result.value
}

$state = @'
(() => { const text = selector => document.querySelector(selector)?.textContent ?? ''; return text('h1') + ' | ' + text('.net') + ' | ' + [...document.querySelectorAll('button.btn')].map(button => button.textContent + (button.getAttribute('aria-disabled') ? '(막힘)' : '') + (button.getAttribute('aria-busy') ? '(진행)' : '')).join(', ') + (document.querySelector('[role=dialog]') ? ' | 확인 창: ' + text('[role=dialog] h2, [role=dialog] b').slice(0, 30) + ' / ' + text('[role=dialog] p').slice(0, 40) : '') + (document.querySelector('[role=alert]') ? ' | 실패 상자: ' + (() => { const box = document.querySelector('[role=alert]').cloneNode(true); box.querySelectorAll('details').forEach(detail => detail.remove()); return box.textContent; })() : '') + ' | 초점: ' + (document.activeElement === document.body ? '없음' : document.activeElement?.getAttribute('aria-label') ?? document.activeElement?.textContent?.slice(0, 20) ?? ''); })()
'@

function Write-Line([string]$Text) { "$(Get-Date -Format 'HH:mm:ss.fff')  $Text" }

function Invoke-Press {
    $label = $Press | ConvertTo-Json
    $found = Invoke-Page "(() => { const found = [...document.querySelectorAll('button')].find(button => (button.getAttribute('aria-label') ?? button.textContent) === $label); if (!found) return 'not found'; if (found.getAttribute('aria-disabled')) return 'disabled'; found.click(); return 'clicked'; })()"
    # -WaitForButton이면 눌릴 때까지 말없이 되풀이한다. 찍는 줄이 반환값에 섞이지 않게 되풀이 여부는 변수로 넘긴다.
    $script:pressing = $found -ne 'clicked' -and $WaitForButton
    if (-not $script:pressing) { Write-Line ">> 누름 `"$Press`": $found" }
}

if ($Ask) { Write-Line ">> 신호 ask `"$Ask`": $(Invoke-Page "window.__TAURI__.event.emit('ask', $($Ask | ConvertTo-Json)).then(() => 'sent')" -Await)" }
if ($Open) {
    # 서비스 글(주소가 들어갈 수 있다)은 찍지 않고 번호 항목만 찍는다. 가려짐은 펼친 글이 가운데 영역 밖으로 나간 px이다.
    $summary = "document.querySelector('[role=alert] summary') ?? document.querySelector('summary')"
    if ($Open -eq 'click') { $null = Invoke-Page "($summary)?.click()" }
    else {
        $null = Invoke-Page "($summary)?.focus()"
        $key = if ($Open -eq 'enter') { @{ key = 'Enter'; code = 'Enter'; windowsVirtualKeyCode = 13; text = "`r" } } else { @{ key = ' '; code = 'Space'; windowsVirtualKeyCode = 32; text = ' ' } }
        $null = Send-Page 'Input.dispatchKeyEvent' ($key + @{ type = 'keyDown' })
        $null = Send-Page 'Input.dispatchKeyEvent' ($key + @{ type = 'keyUp' })
    }
    Start-Sleep -Milliseconds 300
    Write-Line ">> 펼침 ${Open}: $(Invoke-Page "(() => { const detail = ($summary)?.parentElement; if (!detail) return '자세히 없음'; const body = detail.closest('.page, .body'); const box = detail.getBoundingClientRect(), frame = body.getBoundingClientRect(); return (detail.open ? '펼침' : '접힘') + ' | 위 한 줄: ' + (detail.querySelector('summary + p')?.textContent ?? '') + ' | 번호: ' + [...detail.querySelectorAll('li')].map((item, index) => (index + 1) + '. ' + item.textContent).join(' ') + ' | 스크롤 ' + Math.round(body.scrollTop) + ' 넘침 ' + (body.scrollHeight - body.clientHeight) + ' 가려짐 ' + Math.max(0, Math.round(frame.top - box.top), Math.round(box.bottom - frame.bottom)); })()")"
}
$pressing = [bool]$Press
if ($pressing) { Invoke-Press }
$last = $null
$end = (Get-Date).AddSeconds($Seconds)
while ((Get-Date) -lt $end) {
    if ($pressing) { Invoke-Press }
    $now = Invoke-Page $state
    if ($now -ne $last) { Write-Line $now }
    $last = $now
    Start-Sleep -Milliseconds $StepMilliseconds
}
