param(
  [int]$Port = 9333,
  [string]$BaseUrl = 'http://127.0.0.1:8111',
  [string]$OutDir = 'tmp/mobile'
)

$ErrorActionPreference = 'Stop'
New-Item -ItemType Directory -Force -Path $OutDir | Out-Null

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
  $buffer = New-Object byte[] 8388608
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

Send-Cdp 1 'Emulation.setDeviceMetricsOverride' @{ width = 390; height = 844; deviceScaleFactor = 1; mobile = $false }
$null = Receive-Cdp
Send-Cdp 2 'Page.navigate' @{ url = 'about:blank' }
$null = Receive-Cdp
Start-Sleep -Milliseconds 200

$metrics = @'
(() => {
  const de = document.documentElement;
  const wide = [];
  document.querySelectorAll('body *').forEach((el) => {
    const r = el.getBoundingClientRect();
    if (r.width > 0 && (r.right > innerWidth + 1 || r.left < -1)) {
      const name = el.className && typeof el.className === 'string' ? el.className.split(' ')[0] : el.tagName;
      wide.push(name + ':' + Math.round(r.left) + '..' + Math.round(r.right));
    }
  });
  const friends = document.querySelector('.home-sections > .friends');
  const list = document.querySelector('[data-friends-list]');
  const rail = document.querySelector('.rail');
  const toggle = document.querySelector('.rail__toggle');
  const details = document.querySelector('.rail__details');
  const main = document.querySelector('main');
  const listStyle = list ? getComputedStyle(list) : null;
  const avatar = list ? list.querySelector('.friend__avatar') : null;
  const heading = document.querySelector('#friends-heading');
  return JSON.stringify({
    path: location.pathname,
    overflowX: de.scrollWidth - de.clientWidth,
    wide: wide.slice(0, 8),
    friends: friends ? {
      top: Math.round(friends.getBoundingClientRect().top),
      h: Math.round(friends.getBoundingClientRect().height),
      dir: listStyle.flexDirection,
      wrap: listStyle.flexWrap,
      items: list.children.length,
      avatar: avatar ? Math.round(avatar.getBoundingClientRect().width) : null,
      headingAlign: heading ? getComputedStyle(heading.parentElement).justifyContent : null
    } : null,
    controls: (() => {
      const c = document.querySelector('.friends__controls');
      return c ? getComputedStyle(c).display : null;
    })(),
    rail: rail ? {
      h: Math.round(rail.getBoundingClientRect().height),
      toggle: toggle ? getComputedStyle(toggle).display : null,
      open: details ? details.open : null
    } : null,
    mainTop: main ? Math.round(main.getBoundingClientRect().top) : null,
    viewport: [innerWidth, innerHeight]
  });
})()
'@

$pages = @('/home/', '/exchange/items/', '/store/hats/', '/settings/', '/friends/', '/character/', '/terms/', '/shop/', '/discover/popular/')
$results = @()
$id = 10
foreach ($path in $pages) {
  Send-Cdp $id 'Page.navigate' @{ url = "$BaseUrl$path" }
  $null = Receive-Cdp
  $id++
  Start-Sleep -Milliseconds 600
  $m = Evaluate $id $metrics
  $id++
  $results += $m
  $m | ConvertTo-Json -Compress | Write-Output
  Send-Cdp $id 'Page.captureScreenshot' @{ format = 'png'; fromSurface = $true }
  $shot = Receive-Cdp | ConvertFrom-Json
  $id++
  $name = $path.Trim('/') -replace '/', '_'
  if (-not $name) { $name = 'home' }
  [IO.File]::WriteAllBytes((Join-Path $OutDir "$name.png"), [Convert]::FromBase64String($shot.result.data))
}

$overflow = $results | Where-Object { $_.overflowX -gt 1 }
if ($overflow) { throw "horizontal overflow: $(($overflow | ForEach-Object { $_.path }) -join ', ')" }
$expanded = $results | Where-Object { $_.rail -and $_.rail.open }
if ($expanded) { throw "rail expanded by default: $(($expanded | ForEach-Object { $_.path }) -join ', ')" }
$belowFold = $results | Where-Object { $_.mainTop -gt 320 }
if ($belowFold) { throw "content starts below the mobile fold: $(($belowFold | ForEach-Object { "$($_.path)@$($_.mainTop)" }) -join ', ')" }
$rowBad = $results | Where-Object { $_.friends -and $_.friends.dir -ne 'row' }
if ($rowBad) { throw "home friends are not a row: $(($rowBad | ForEach-Object { $_.path }) -join ', ')" }
$wrapBad = $results | Where-Object { $_.friends -and $_.friends.wrap -ne 'nowrap' }
if ($wrapBad) { throw "friends wrap into rows on mobile: $(($wrapBad | ForEach-Object { $_.path }) -join ', ')" }
$arrowBad = $results | Where-Object { $_.path -eq '/home/' -and $_.controls -ne 'flex' }
if ($arrowBad) { throw "friends arrows hidden on mobile: $(($arrowBad | ForEach-Object { $_.controls }) -join ', ')" }

$ws.Dispose()
Write-Output "SHOTS_OK $OutDir"
