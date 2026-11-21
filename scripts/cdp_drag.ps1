param([int]$Port = 9222, [string]$Url = 'http://127.0.0.1:8080/home/')

$ErrorActionPreference = 'Stop'

$targets = (Invoke-WebRequest "http://127.0.0.1:$Port/json/list" -UseBasicParsing).Content | ConvertFrom-Json
$page = $targets | Where-Object { $_.type -eq 'page' } | Select-Object -First 1
if (-not $page) { throw 'no page target' }

$ws = [System.Net.WebSockets.ClientWebSocket]::new()
$ws.ConnectAsync([Uri]$page.webSocketDebuggerUrl, [Threading.CancellationToken]::None).Wait()

function Send-Cdp($id, $method, $params) {
  $json = @{ id = $id; method = $method; params = $params } | ConvertTo-Json -Depth 12 -Compress
  $bytes = [Text.Encoding]::UTF8.GetBytes($json)
  $ws.SendAsync([ArraySegment[byte]]::new($bytes), [System.Net.WebSockets.WebSocketMessageType]::Text, $true, [Threading.CancellationToken]::None).Wait()
}

function Receive-Cdp {
  $buffer = New-Object byte[] 1048576
  $seg = [ArraySegment[byte]]::new($buffer)
  $sb = [Text.StringBuilder]::new()
  do {
    $res = $ws.ReceiveAsync($seg, [Threading.CancellationToken]::None).Result
    [void]$sb.Append([Text.Encoding]::UTF8.GetString($buffer, 0, $res.Count))
  } while (-not $res.EndOfMessage)
  return $sb.ToString()
}

function Evaluate($id, $expression) {
  Send-Cdp $id 'Runtime.evaluate' @{ expression = $expression; returnByValue = $true }
  $reply = Receive-Cdp | ConvertFrom-Json
  if ($reply.result.exceptionDetails) { throw ($reply.result.exceptionDetails | ConvertTo-Json -Compress) }
  return ($reply.result.result.value | ConvertFrom-Json)
}

Send-Cdp 1 'Page.navigate' @{ url = $Url }
$null = Receive-Cdp
Start-Sleep -Seconds 2

$geometry = @'
(() => {
  window.__drags = 0;
  document.addEventListener('dragstart', () => { window.__drags += 1; }, true);
  const list = document.querySelector('[data-drag-rail]');
  const avatar = list.querySelector('.friend__avatar');
  const first = list.children[0];
  const second = list.children[1];
  const friends = document.querySelector('.home-sections > .friends');
  const heading = document.querySelector('#friends-heading');
  const badge = heading && heading.querySelector('.rail-badge');
  const arrow = heading && heading.querySelector('.section-heading__icon');
  const box = avatar.getBoundingClientRect();
  const cs = getComputedStyle(first);
  const column = document.querySelector('.home-sections > .friends');
  const link = heading.querySelector('.section-heading__link');
  const cr = column.getBoundingClientRect();
  const lr = link.getBoundingClientRect();
  return JSON.stringify({
    x: Math.round(box.x + box.width / 2),
    y: Math.round(box.y + box.height / 2),
    avatar: Math.round(box.width),
    centers: {
      column: Math.round(cr.x + cr.width / 2),
      heading: Math.round(lr.x + lr.width / 2),
      avatar: Math.round(box.x + box.width / 2)
    },
    pitch: Math.round(second.getBoundingClientRect().top - first.getBoundingClientRect().top),
    clientH: list.clientHeight,
    scrollH: list.scrollHeight,
    scrollbarWidth: getComputedStyle(list).scrollbarWidth,
    scrollbarPx: list.offsetWidth - list.clientWidth,
    overflowY: getComputedStyle(list).overflowY,
    bottomGap: Math.round(innerHeight - list.getBoundingClientRect().bottom),
    arrows: document.querySelectorAll('.friends__controls [data-drag-previous], .friends__controls [data-drag-next]').length,
    arrowBox: (() => {
      const button = document.querySelector('.friends__controls [data-drag-next]');
      if (!button) return null;
      const r = button.getBoundingClientRect();
      return { w: Math.round(r.width), h: Math.round(r.height) };
    })(),
    previousDisabled: !!document.querySelector('.friends__controls [data-drag-previous]')?.disabled,
    listBottom: Math.round(list.getBoundingClientRect().bottom),
    viewport: innerHeight,
    basis: cs.flexBasis,
    rows: list.children.length,
    names: document.querySelectorAll('.home-sections .friends .friend__name').length,
    badge: badge ? badge.textContent.trim() : null,
    badgeBeforeArrow: badge && arrow ? badge.getBoundingClientRect().right <= arrow.getBoundingClientRect().left : false
  });
})()
'@

$geo = Evaluate 2 $geometry
$geo | ConvertTo-Json -Compress | Write-Output
if ($geo.scrollH -le $geo.clientH) { throw 'friends list has nothing to drag' }

Send-Cdp 30 'Input.dispatchMouseEvent' @{ type = 'mouseMoved'; x = $geo.x; y = $geo.y; button = 'none'; buttons = 0 }
$null = Receive-Cdp
Start-Sleep -Milliseconds 150
$hover = Evaluate 31 @'
(() => {
  const link = document.querySelector('[data-drag-rail] .friend');
  const cs = getComputedStyle(link);
  return JSON.stringify({
    background: cs.backgroundColor,
    shadow: cs.boxShadow,
    outline: cs.outlineStyle
  });
})()
'@
$hover | ConvertTo-Json -Compress | Write-Output
if ($hover.background -ne 'rgba(0, 0, 0, 0)') { throw "hover changes the row background: $($hover.background)" }
if ($hover.shadow -ne 'none') { throw "hover adds a shadow: $($hover.shadow)" }

Send-Cdp 3 'Input.dispatchMouseEvent' @{ type = 'mousePressed'; x = $geo.x; y = $geo.y; button = 'left'; buttons = 1; clickCount = 1; pointerType = 'mouse' }
$null = Receive-Cdp
foreach ($step in 1..5) {
  $y = $geo.y - (12 * $step)
  Send-Cdp (10 + $step) 'Input.dispatchMouseEvent' @{ type = 'mouseMoved'; x = $geo.x; y = $y; button = 'left'; buttons = 1; pointerType = 'mouse' }
  $null = Receive-Cdp
  Start-Sleep -Milliseconds 30
}
Send-Cdp 20 'Input.dispatchMouseEvent' @{ type = 'mouseReleased'; x = $geo.x; y = ($geo.y - 60); button = 'left'; buttons = 0; clickCount = 1; pointerType = 'mouse' }
$null = Receive-Cdp
Start-Sleep -Milliseconds 500

$post = Evaluate 21 @'
(() => {
  const list = document.querySelector('[data-drag-rail]');
  return JSON.stringify({
    scrollTop: Math.round(list.scrollTop),
    drags: window.__drags,
    path: location.pathname
  });
})()
'@
$post | ConvertTo-Json -Compress | Write-Output

Send-Cdp 22 'Input.dispatchMouseEvent' @{ type = 'mouseWheel'; x = $geo.x; y = $geo.y; deltaX = 0; deltaY = -400 }
$null = Receive-Cdp
Start-Sleep -Milliseconds 250
$wheel = Evaluate 23 @'
(() => {
  const list = document.querySelector('[data-drag-rail]');
  return JSON.stringify({ scrollTop: Math.round(list.scrollTop), page: Math.round(scrollY) });
})()
'@
$wheel | ConvertTo-Json -Compress | Write-Output
if ($wheel.scrollTop -ne $post.scrollTop) { throw "wheel scrolls the friends rail: $($post.scrollTop) -> $($wheel.scrollTop)" }

$null = Evaluate 24 @'
(() => { document.querySelector('.friends__controls [data-drag-next]').click(); return JSON.stringify({ ok: true }); })()
'@
Start-Sleep -Milliseconds 450
$afterNext = Evaluate 25 @'
(() => {
  const list = document.querySelector('[data-drag-rail]');
  const next = document.querySelector('.friends__controls [data-drag-next]');
  const prev = document.querySelector('.friends__controls [data-drag-previous]');
  return JSON.stringify({ scrollTop: Math.round(list.scrollTop), nextDisabled: next.disabled, previousDisabled: prev.disabled });
})()
'@
$afterNext | ConvertTo-Json -Compress | Write-Output
if ($afterNext.scrollTop -le $post.scrollTop) { throw "next arrow did not advance: $($post.scrollTop) -> $($afterNext.scrollTop)" }

$null = Evaluate 26 @'
(() => { document.querySelector('.friends__controls [data-drag-previous]').click(); return JSON.stringify({ ok: true }); })()
'@
Start-Sleep -Milliseconds 450
$afterPrev = Evaluate 27 @'
(() => { const list = document.querySelector('[data-drag-rail]'); return JSON.stringify({ scrollTop: Math.round(list.scrollTop) }); })()
'@
$afterPrev | ConvertTo-Json -Compress | Write-Output
if ($afterPrev.scrollTop -ge $afterNext.scrollTop) { throw "previous arrow did not go back: $($afterNext.scrollTop) -> $($afterPrev.scrollTop)" }

Send-Cdp 28 'Page.captureScreenshot' @{ format = 'png'; fromSurface = $true }
$shot = Receive-Cdp | ConvertFrom-Json
[IO.File]::WriteAllBytes((Join-Path (Get-Location) 'tmp/desktop-friends.png'), [Convert]::FromBase64String($shot.result.data))

$ws.Dispose()

if ($post.scrollTop -le 0) { throw 'drag did not scroll the friends rail' }
if ($post.drags -ne 0) { throw 'native link drag fired' }
if ($geo.rows -ne 14) { throw "expected 14 friend rows, saw $($geo.rows)" }
if ($geo.names -ne 0) { throw "expected no name labels, saw $($geo.names)" }
if ($geo.badge -ne '99+') { throw 'home friends badge missing' }
if (-not $geo.badgeBeforeArrow) { throw 'badge is not before the arrow' }
if ($geo.pitch -lt 92 -or $geo.pitch -gt 104) { throw "row pitch wrong: $($geo.pitch)" }
if ($geo.avatar -lt 84) { throw "avatar too small: $($geo.avatar)" }
if ($geo.overflowY -ne 'hidden') { throw "friends rail is wheel-scrollable: $($geo.overflowY)" }
if ($geo.bottomGap -lt 24) { throw "no visible ending below the column: $($geo.bottomGap)px" }
if ($geo.arrows -ne 2) { throw "friends arrows missing: $($geo.arrows)" }
if (-not $geo.arrowBox -or $geo.arrowBox.w -lt 20) { throw "friends arrows are not rendered: $($geo.arrowBox | ConvertTo-Json -Compress)" }
if (-not $geo.previousDisabled) { throw 'previous arrow is not disabled at the top' }
if ([Math]::Abs($geo.centers.heading - $geo.centers.column) -gt 2) { throw "heading off centre: $($geo.centers | ConvertTo-Json -Compress)" }
if ([Math]::Abs($geo.centers.avatar - $geo.centers.column) -gt 2) { throw "avatars off centre: $($geo.centers | ConvertTo-Json -Compress)" }
if ($geo.scrollbarWidth -ne 'none' -or $geo.scrollbarPx -ne 0) { throw "visible scrollbar: $($geo.scrollbarWidth) / $($geo.scrollbarPx)px" }
if ($geo.listBottom -gt $geo.viewport) { throw "friends list runs past the viewport: $($geo.listBottom) > $($geo.viewport)" }
Write-Output 'DRAG_OK'
