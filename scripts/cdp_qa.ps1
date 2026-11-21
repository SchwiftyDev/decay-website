param(
  [int]$Port = 9333,
  [string]$BaseUrl = 'http://127.0.0.1:8127',
  [string]$OutDir = 'tmp/qa'
)

$ErrorActionPreference = 'Stop'
New-Item -ItemType Directory -Force -Path $OutDir | Out-Null

$targets = (Invoke-WebRequest "http://127.0.0.1:$Port/json/list" -UseBasicParsing).Content | ConvertFrom-Json
$page = $targets | Where-Object { $_.type -eq 'page' } | Select-Object -First 1
if (-not $page) { throw 'no page target' }

$ws = [System.Net.WebSockets.ClientWebSocket]::new()
$ws.ConnectAsync([Uri]$page.webSocketDebuggerUrl, [Threading.CancellationToken]::None).Wait()

$script:cdpId = 100
$script:fails = @()

function Invoke-Cdp($method, $params) {
  $script:cdpId += 1
  $json = @{ id = $script:cdpId; method = $method; params = $params } | ConvertTo-Json -Depth 12 -Compress
  $bytes = [Text.Encoding]::UTF8.GetBytes($json)
  $ws.SendAsync([ArraySegment[byte]]::new($bytes), [System.Net.WebSockets.WebSocketMessageType]::Text, $true, [Threading.CancellationToken]::None).Wait()
  $buffer = New-Object byte[] 16777216
  $seg = [ArraySegment[byte]]::new($buffer)
  $sb = [Text.StringBuilder]::new()
  do {
    $res = $ws.ReceiveAsync($seg, [Threading.CancellationToken]::None).Result
    [void]$sb.Append([Text.Encoding]::UTF8.GetString($buffer, 0, $res.Count))
  } while (-not $res.EndOfMessage)
  return $sb.ToString()
}

function Evaluate($expression) {
  $reply = Invoke-Cdp 'Runtime.evaluate' @{ expression = $expression; returnByValue = $true } | ConvertFrom-Json
  if ($reply.result.exceptionDetails) { throw ($reply.result.exceptionDetails | ConvertTo-Json -Compress) }
  $value = $reply.result.result.value
  if ($null -eq $value) { return $null }
  return ($value | ConvertFrom-Json)
}

function Shot($name) {
  $shot = Invoke-Cdp 'Page.captureScreenshot' @{ format = 'png'; fromSurface = $true } | ConvertFrom-Json
  [IO.File]::WriteAllBytes((Join-Path $OutDir $name), [Convert]::FromBase64String($shot.result.data))
}

function Navigate($url) {
  $null = Invoke-Cdp 'Page.navigate' @{ url = $url }
  Start-Sleep -Milliseconds 900
}

function MoveMouse($x, $y) {
  $null = Invoke-Cdp 'Input.dispatchMouseEvent' @{ type = 'mouseMoved'; x = $x; y = $y; button = 'none'; buttons = 0 }
  Start-Sleep -Milliseconds 120
}

function Press($x, $y) {
  $null = Invoke-Cdp 'Input.dispatchMouseEvent' @{ type = 'mousePressed'; x = $x; y = $y; button = 'left'; buttons = 1; clickCount = 1 }
}

function Release($x, $y) {
  $null = Invoke-Cdp 'Input.dispatchMouseEvent' @{ type = 'mouseReleased'; x = $x; y = $y; button = 'left'; buttons = 0; clickCount = 1 }
}

function Check([string]$label, [bool]$cond, [string]$detail = '') {
  if ($cond) { Write-Output "PASS $label" }
  else { Write-Output "FAIL $label $detail"; $script:fails += $label }
}

$desktop = @'
(() => {
  const friends = document.querySelector('.home-sections > .friends');
  const list = document.querySelector('[data-drag-rail]');
  const lr = list.getBoundingClientRect();
  const partial = Array.from(list.children).filter((li) => {
    const r = li.getBoundingClientRect();
    return r.top < lr.bottom - 8 && r.bottom > lr.bottom + 1;
  }).length;
  const controls = document.querySelector('.friends__controls');
  const next = controls.querySelector('[data-drag-next]');
  const prev = controls.querySelector('[data-drag-previous]');
  const friendsHeading = document.querySelector('#friends-heading .section-heading__link');
  const favHeading = document.querySelector('.carousel .section-heading__link');
  const fs = getComputedStyle(friendsHeading);
  const vs = getComputedStyle(favHeading);
  const avatarBox = document.querySelector('[data-drag-rail] .friend__avatar').getBoundingClientRect();
  const columnBox = friends.getBoundingClientRect();
  const prevBox = prev.getBoundingClientRect();
  const nextBox = next.getBoundingClientRect();
  const stack = {
    prevX: Math.round(prevBox.x),
    nextX: Math.round(nextBox.x),
    prevTop: Math.round(prevBox.top),
    prevBottom: Math.round(prevBox.bottom),
    nextTop: Math.round(nextBox.top),
    right: Math.round(Math.max(prevBox.right, nextBox.right))
  };
  return JSON.stringify({
    restBg: fs.backgroundColor,
    centers: {
      column: Math.round(columnBox.x + columnBox.width / 2),
      heading: Math.round(friendsHeading.getBoundingClientRect().x + friendsHeading.getBoundingClientRect().width / 2),
      avatar: Math.round(avatarBox.x + avatarBox.width / 2)
    },
    overflowX: document.documentElement.scrollWidth - document.documentElement.clientWidth,
    arrows: controls.querySelectorAll('button').length,
    stack: stack,
    avatarLeft: Math.round(avatarBox.x),
    headingBottom: Math.round(document.querySelector('#friends-heading').getBoundingClientRect().bottom),
    previousDisabled: prev.disabled,
    arrowWidth: Math.round(next.getBoundingClientRect().width),
    gap: Math.round(innerHeight - lr.bottom),
    listBottom: Math.round(lr.bottom),
    partialRows: partial,
    heading: { pad: fs.paddingInlineStart, radius: fs.borderRadius, height: Math.round(friendsHeading.getBoundingClientRect().height) },
    favourite: { pad: vs.paddingInlineStart, radius: vs.borderRadius, height: Math.round(favHeading.getBoundingClientRect().height) },
    scrollTop: Math.round(list.scrollTop),
    stickyTop: Math.round(friends.getBoundingClientRect().top)
  });
})()
'@

# ---------- Desktop ----------
$null = Invoke-Cdp 'Emulation.setDeviceMetricsOverride' @{ width = 1280; height = 900; deviceScaleFactor = 1; mobile = $false }
Navigate "$BaseUrl/home/"
MoveMouse 5 5
$d = Evaluate $desktop
$d | ConvertTo-Json -Compress | Write-Output
Shot 'desktop-top.png'

Check 'desktop has no horizontal overflow' ($d.overflowX -eq 0) "$($d.overflowX)px"
Check 'two step arrows render' ($d.arrows -eq 2 -and $d.arrowWidth -ge 20) "$($d.arrows) / $($d.arrowWidth)px"
Check 'arrows stack left of the avatars, under the heading' (([Math]::Abs($d.stack.prevX - $d.stack.nextX) -le 1) -and ($d.stack.nextTop -ge $d.stack.prevBottom) -and ($d.stack.prevTop -ge $d.headingBottom) -and ($d.stack.right -le ($d.avatarLeft - 4))) (($d.stack | ConvertTo-Json -Compress) + ' avatar ' + $d.avatarLeft)
Check 'up arrow starts disabled' ($d.previousDisabled -eq $true)
Check 'column ends with a visible gutter' ($d.gap -ge 24) "$($d.gap)px"
Check 'last row is clipped at the end' ($d.partialRows -ge 1) "$($d.partialRows) rows"
Check 'heading pill matches favourites' (($d.heading.pad -eq $d.favourite.pad) -and ($d.heading.radius -eq $d.favourite.radius) -and ($d.heading.height -eq $d.favourite.height)) ($d.heading | ConvertTo-Json -Compress) + ' vs ' + ($d.favourite | ConvertTo-Json -Compress)
Check 'heading has no resting background' ($d.restBg -eq 'rgba(0, 0, 0, 0)') "$($d.restBg)"
Check 'heading and avatars share a centre' (([Math]::Abs($d.centers.heading - $d.centers.column) -le 2) -and ([Math]::Abs($d.centers.avatar - $d.centers.column) -le 2)) ($d.centers | ConvertTo-Json -Compress)

$friendsLabel = Evaluate @'
(() => {
  const r = document.querySelector('#friends-heading .section-heading__link span').getBoundingClientRect();
  return JSON.stringify({ x: Math.round(r.x + r.width / 2), y: Math.round(r.y + r.height / 2) });
})()
'@
MoveMouse $friendsLabel.x $friendsLabel.y
$friendsHover = Evaluate @'
(() => { const cs = getComputedStyle(document.querySelector('#friends-heading .section-heading__link')); return JSON.stringify({ bg: cs.backgroundColor, shadow: cs.boxShadow }); })()
'@
Shot 'desktop-hover-friends.png'

$favouriteLabel = Evaluate @'
(() => {
  const r = document.querySelector('.carousel .section-heading__link span').getBoundingClientRect();
  return JSON.stringify({ x: Math.round(r.x + r.width / 2), y: Math.round(r.y + r.height / 2) });
})()
'@
MoveMouse $favouriteLabel.x $favouriteLabel.y
$favouriteHover = Evaluate @'
(() => { const cs = getComputedStyle(document.querySelector('.carousel .section-heading__link')); return JSON.stringify({ bg: cs.backgroundColor, shadow: cs.boxShadow }); })()
'@
Check 'friends heading hover matches favourites' (($friendsHover.bg -eq $favouriteHover.bg) -and ($friendsHover.bg -ne 'rgba(0, 0, 0, 0)')) "$($friendsHover.bg) vs $($favouriteHover.bg)"

$avatarPoint = Evaluate @'
(() => {
  const r = document.querySelector('[data-drag-rail] .friend__avatar').getBoundingClientRect();
  return JSON.stringify({ x: Math.round(r.x + r.width / 2), y: Math.round(r.y + r.height / 2) });
})()
'@
MoveMouse $avatarPoint.x $avatarPoint.y
$rowHover = Evaluate @'
(() => { const cs = getComputedStyle(document.querySelector('[data-drag-rail] .friend')); return JSON.stringify({ bg: cs.backgroundColor, shadow: cs.boxShadow }); })()
'@
Check 'rows stay hover-free' (($rowHover.bg -eq 'rgba(0, 0, 0, 0)') -and ($rowHover.shadow -eq 'none')) "$($rowHover.bg)"

$arrowPoint = Evaluate @'
(() => {
  const r = document.querySelector(".friends__controls [data-drag-next]").getBoundingClientRect();
  const hit = document.elementFromPoint(r.x + r.width / 2, r.y + r.height / 2);
  return JSON.stringify({ x: Math.round(r.x + r.width / 2), y: Math.round(r.y + r.height / 2), hit: !!(hit && hit.closest("[data-drag-next]")) });
})()
'@
Check 'down arrow is the topmost hit target' ($arrowPoint.hit -eq $true)
$beforeDown = (Evaluate '(() => { const l = document.querySelector("[data-drag-rail]"); return JSON.stringify({ t: Math.round(l.scrollTop) }); })()').t
MoveMouse $arrowPoint.x $arrowPoint.y
Press $arrowPoint.x $arrowPoint.y
Release $arrowPoint.x $arrowPoint.y
Start-Sleep -Milliseconds 80
$midDown = Evaluate '(() => { const l = document.querySelector("[data-drag-rail]"); return JSON.stringify({ t: Math.round(l.scrollTop), snap: getComputedStyle(l).scrollSnapType }); })()'
Start-Sleep -Milliseconds 400
$afterDown = (Evaluate '(() => { const l = document.querySelector("[data-drag-rail]"); return JSON.stringify({ t: Math.round(l.scrollTop) }); })()').t
Check 'down arrow glides with snap off, like a carousel' ($midDown.t -gt $beforeDown -and $midDown.t -lt $afterDown -and $midDown.snap -eq 'none') "$beforeDown -> $($midDown.t) ($($midDown.snap)) -> $afterDown"
Check 'down arrow steps forward' ($afterDown -gt $beforeDown) "$beforeDown -> $afterDown"
Check 'one click moves one row' (($afterDown - $beforeDown) -ge 80 -and ($afterDown - $beforeDown) -le 120) "$($afterDown - $beforeDown)px"

$prevPoint = Evaluate @'
(() => {
  const r = document.querySelector(".friends__controls [data-drag-previous]").getBoundingClientRect();
  return JSON.stringify({ x: Math.round(r.x + r.width / 2), y: Math.round(r.y + r.height / 2) });
})()
'@
MoveMouse $prevPoint.x $prevPoint.y
Press $prevPoint.x $prevPoint.y
Release $prevPoint.x $prevPoint.y
Start-Sleep -Milliseconds 450
$afterUp = (Evaluate '(() => { const l = document.querySelector("[data-drag-rail]"); return JSON.stringify({ t: Math.round(l.scrollTop) }); })()').t
Check 'up arrow steps back' ($afterUp -lt $afterDown) "$afterDown -> $afterUp"

$null = Invoke-Cdp 'Input.dispatchMouseEvent' @{ type = 'mouseWheel'; x = $avatarPoint.x; y = $avatarPoint.y; deltaX = 0; deltaY = -300 }
Start-Sleep -Milliseconds 250
$afterWheel = (Evaluate '(() => { const l = document.querySelector("[data-drag-rail]"); return JSON.stringify({ t: Math.round(l.scrollTop) }); })()').t
Check 'wheel leaves the column alone' ($afterWheel -eq $afterUp) "$afterUp -> $afterWheel"

$null = Evaluate '(() => { window.__drags = 0; document.addEventListener("dragstart", () => { window.__drags += 1; }, true); return JSON.stringify({ ok: true }); })()'
Press $avatarPoint.x $avatarPoint.y
foreach ($step in 1..4) {
  $null = Invoke-Cdp 'Input.dispatchMouseEvent' @{ type = 'mouseMoved'; x = $avatarPoint.x; y = ($avatarPoint.y - 20 * $step); button = 'left'; buttons = 1 }
  Start-Sleep -Milliseconds 30
}
Release $avatarPoint.x ($avatarPoint.y - 80)
Start-Sleep -Milliseconds 450
$afterDrag = Evaluate '(() => { const l = document.querySelector("[data-drag-rail]"); return JSON.stringify({ t: Math.round(l.scrollTop), drags: window.__drags }); })()'
Check 'drag scrolls the column' ($afterDrag.t -gt 0) "$($afterDrag.t)"
Check 'drag is not a link drag' ($afterDrag.drags -eq 0) "$($afterDrag.drags)"

$null = Evaluate '(() => { window.scrollTo(0, 500); return JSON.stringify({ ok: true }); })()'
Start-Sleep -Milliseconds 300
$scrolled = Evaluate @'
(() => {
  const friends = document.querySelector('.home-sections > .friends');
  const list = document.querySelector('[data-drag-rail]');
  const r = friends.getBoundingClientRect();
  const lr = list.getBoundingClientRect();
  return JSON.stringify({
    scrollY: Math.round(scrollY),
    top: Math.round(r.top),
    bottom: Math.round(r.bottom),
    gap: Math.round(innerHeight - lr.bottom)
  });
})()
'@
$scrolled | ConvertTo-Json -Compress | Write-Output
Shot 'desktop-scrolled.png'
Check 'column sticks under the top bar' ([Math]::Abs($scrolled.top - 72) -le 6) "$($scrolled.top)"
Check 'gutter survives scrolling' ($scrolled.gap -ge 16) "$($scrolled.gap)px"

# ---------- Mobile ----------
$null = Invoke-Cdp 'Emulation.setDeviceMetricsOverride' @{ width = 390; height = 844; deviceScaleFactor = 1; mobile = $false }
Navigate "$BaseUrl/home/"
$m = Evaluate @'
(() => {
  const list = document.querySelector('[data-drag-rail]');
  const cs = getComputedStyle(list);
  const controls = document.querySelector('.friends__controls');
  const details = document.querySelector('.rail__details');
  return JSON.stringify({
    overflowX: document.documentElement.scrollWidth - document.documentElement.clientWidth,
    dir: cs.flexDirection,
    wrap: cs.flexWrap,
    overflow: cs.overflow,
    controls: controls ? getComputedStyle(controls).display : null,
    arrows: controls ? controls.querySelectorAll('button').length : 0,
    avatar: Math.round(list.querySelector('.friend__avatar').getBoundingClientRect().width),
    scrollWidth: list.scrollWidth,
    clientWidth: list.clientWidth,
    scrollLeft: Math.round(list.scrollLeft),
    mainTop: Math.round(document.querySelector('main').getBoundingClientRect().top),
    railOpen: details ? details.open : null,
    railHeight: Math.round(document.querySelector('.rail').getBoundingClientRect().height)
  });
})()
'@
$m | ConvertTo-Json -Compress | Write-Output
Shot 'mobile-top.png'
Check 'mobile has no horizontal overflow' ($m.overflowX -eq 0) "$($m.overflowX)px"
Check 'mobile friends are one row' ($m.dir -eq 'row' -and $m.wrap -eq 'nowrap') "$($m.dir)/$($m.wrap)"
Check 'mobile arrows show like the rails' ($m.controls -eq 'flex' -and $m.arrows -eq 2) "$($m.controls)/$($m.arrows)"
Check 'mobile row actually overflows for dragging' ($m.scrollWidth -gt $m.clientWidth) "$($m.scrollWidth)/$($m.clientWidth)"
Check 'mobile rail starts collapsed' ($m.railOpen -eq $false -and $m.railHeight -lt 100) "$($m.railOpen)/$($m.railHeight)"

$mAvatar = Evaluate @'
(() => {
  const r = document.querySelector('[data-drag-rail] .friend__avatar').getBoundingClientRect();
  return JSON.stringify({ x: Math.round(r.x + r.width / 2), y: Math.round(r.y + r.height / 2) });
})()
'@
Press $mAvatar.x $mAvatar.y
foreach ($step in 1..4) {
  $null = Invoke-Cdp 'Input.dispatchMouseEvent' @{ type = 'mouseMoved'; x = ($mAvatar.x - 22 * $step); y = $mAvatar.y; button = 'left'; buttons = 1 }
  Start-Sleep -Milliseconds 30
}
Release ($mAvatar.x - 88) $mAvatar.y
Start-Sleep -Milliseconds 450
$mDrag = (Evaluate '(() => { const l = document.querySelector("[data-drag-rail]"); return JSON.stringify({ left: Math.round(l.scrollLeft) }); })()').left
Check 'mobile friends drag horizontally' ($mDrag -gt 0) "$mDrag"
Shot 'mobile-row-dragged.png'

$null = Invoke-Cdp 'Input.dispatchMouseEvent' @{ type = 'mouseWheel'; x = $mAvatar.x; y = $mAvatar.y; deltaX = 0; deltaY = -300 }
Start-Sleep -Milliseconds 250
$mWheel = (Evaluate '(() => { const l = document.querySelector("[data-drag-rail]"); return JSON.stringify({ left: Math.round(l.scrollLeft) }); })()').left
Check 'mobile wheel does not scroll the row' ($mWheel -eq $mDrag) "$mDrag -> $mWheel"

$null = Evaluate '(() => { document.querySelector(".rail__toggle").click(); return JSON.stringify({ ok: true }); })()'
Start-Sleep -Milliseconds 300
$nav = Evaluate @'
(() => {
  const details = document.querySelector('.rail__details');
  return JSON.stringify({
    open: details.open,
    height: Math.round(document.querySelector('.rail').getBoundingClientRect().height),
    mainTop: Math.round(document.querySelector('main').getBoundingClientRect().top)
  });
})()
'@
$nav | ConvertTo-Json -Compress | Write-Output
Shot 'mobile-nav-open.png'
Check 'browse opens on tap' ($nav.open -eq $true -and $nav.height -gt 200) "$($nav.open)/$($nav.height)"
$null = Evaluate '(() => { document.querySelector(".rail__toggle").click(); return JSON.stringify({ ok: true }); })()'
Start-Sleep -Milliseconds 250
$navClosed = (Evaluate '(() => { return JSON.stringify({ open: document.querySelector(".rail__details").open }); })()').open
Check 'browse closes again' ($navClosed -eq $false)

$carouselBefore = (Evaluate '(() => { return JSON.stringify({ left: Math.round(document.querySelector(".carousel__rail").scrollLeft) }); })()').left
$null = Evaluate '(() => { document.querySelector(".carousel__arrow[data-carousel-next]").click(); return JSON.stringify({ ok: true }); })()'
Start-Sleep -Milliseconds 450
$carouselAfter = (Evaluate '(() => { return JSON.stringify({ left: Math.round(document.querySelector(".carousel__rail").scrollLeft) }); })()').left
Check 'mobile carousel arrow works' ($carouselAfter -gt $carouselBefore) "$carouselBefore -> $carouselAfter"

# ---------- Tablet ----------
$null = Invoke-Cdp 'Emulation.setDeviceMetricsOverride' @{ width = 768; height = 900; deviceScaleFactor = 1; mobile = $false }
Navigate "$BaseUrl/home/"
$t = Evaluate @'
(() => {
  const list = document.querySelector('[data-drag-rail]');
  const cs = getComputedStyle(list);
  const details = document.querySelector('.rail__details');
  return JSON.stringify({
    overflowX: document.documentElement.scrollWidth - document.documentElement.clientWidth,
    dir: cs.flexDirection,
    wrap: cs.flexWrap,
    controls: getComputedStyle(document.querySelector('.friends__controls')).display,
    railOpen: details.open,
    mainTop: Math.round(document.querySelector('main').getBoundingClientRect().top)
  });
})()
'@
$t | ConvertTo-Json -Compress | Write-Output
Shot 'tablet-home.png'
Check 'tablet has no horizontal overflow' ($t.overflowX -eq 0) "$($t.overflowX)px"
Check 'tablet friends stay a row' ($t.dir -eq 'row' -and $t.wrap -eq 'nowrap') "$($t.dir)/$($t.wrap)"
Check 'tablet arrows show like the rails' ($t.controls -eq 'flex') "$($t.controls)"
Check 'tablet rail collapsed' ($t.railOpen -eq $false) "$($t.railOpen)"

$ws.Dispose()
if ($script:fails.Count -gt 0) { throw "QA failures: $($script:fails -join '; ')" }
Write-Output 'QA_OK'
