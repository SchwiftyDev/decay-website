$ErrorActionPreference = 'Stop'

$targets = (Invoke-WebRequest 'http://localhost:9222/json/list' -UseBasicParsing).Content | ConvertFrom-Json
$page = $targets | Where-Object { $_.url -like 'http://127.0.0.1:8080*' -and $_.type -eq 'page' } | Select-Object -First 1
$ws = [System.Net.WebSockets.ClientWebSocket]::new()
$ws.ConnectAsync([Uri]$page.webSocketDebuggerUrl, [Threading.CancellationToken]::None).Wait()

function Send-Cdp($id, $method, $params) {
  $json = @{ id = $id; method = $method; params = $params } | ConvertTo-Json -Depth 10 -Compress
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

$expr = @'
(() => {
  const link = document.querySelector('[data-friends-request] .friend');
  const badge = document.querySelector('.friend__badge');
  const avatar = document.querySelector('[data-friends-request] .friend__avatar');
  if (!badge) return JSON.stringify({ error: 'no badge' });
  const bs = getComputedStyle(badge);
  const lb = link.getBoundingClientRect();
  const bb = badge.getBoundingClientRect();
  const ab = avatar.getBoundingClientRect();
  return JSON.stringify({
    text: badge.textContent.trim(),
    position: bs.position,
    background: bs.backgroundColor,
    color: bs.color,
    borderRadius: bs.borderRadius,
    border: bs.borderTopWidth + ' ' + bs.borderTopStyle,
    outline: bs.outlineStyle + ' ' + bs.outlineWidth,
    fontSize: bs.fontSize,
    fontWeight: bs.fontWeight,
    linkPos: getComputedStyle(link).position,
    badgeBox: { top: Math.round(bb.top), right: Math.round(bb.right), w: Math.round(bb.width), h: Math.round(bb.height) },
    avatarBox: { top: Math.round(ab.top), right: Math.round(ab.right), w: Math.round(ab.width), h: Math.round(ab.height) },
    docOverflow: document.documentElement.scrollWidth - document.documentElement.clientWidth
  });
})()
'@

Send-Cdp 1 'Page.navigate' @{ url = 'http://127.0.0.1:8080/home' }
$null = Receive-Cdp
Start-Sleep -Seconds 2
Send-Cdp 2 'Runtime.evaluate' @{ expression = 'document.fonts.ready.then(() => new Promise(r => requestAnimationFrame(() => requestAnimationFrame(r)))).then(() => "ready")'; awaitPromise = $true; returnByValue = $true }
$null = Receive-Cdp

Send-Cdp 3 'Runtime.evaluate' @{ expression = $expr; returnByValue = $true }
$resp = Receive-Cdp
$ws.Dispose()
$resp | Write-Output