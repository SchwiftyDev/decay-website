$html = (Invoke-WebRequest 'http://127.0.0.1:8080/home' -UseBasicParsing).Content
$badge = [regex]::Match($html, '<span class="friend__badge">[\s\S]{0,200}?</span>\s*</span>').Value
Write-Host ('BADGE_HTML: ' + ($badge -replace '\s+', ' '))
Write-Host ('BADGE_CLASS_COUNT: ' + ([regex]::Matches($html, 'class="friend__badge"')).Count)
Write-Host ('CSS_URL: ' + [regex]::Match($html, '/assets/[a-f0-9]{64}/site.css').Value)
$css = (Invoke-WebRequest ('http://127.0.0.1:8080' + [regex]::Match($html, '/assets/[a-f0-9]{64}/site.css').Value) -UseBasicParsing).Content
Write-Host ('CSS_HAS_BADGE_RULE: ' + $css.Contains('.friend__badge'))
Write-Host ('CSS_BADGE_SIGNAL: ' + ([regex]::Match($css, '\.friend__badge\s*\{[^}]*background:\s*var\(--color-signal\)')).Success)
$tokens = (Invoke-WebRequest ('http://127.0.0.1:8080' + [regex]::Match($html, '/assets/[a-f0-9]{64}/tokens.css').Value) -UseBasicParsing).Content
Write-Host ('TOKEN_SIGNAL: ' + [regex]::Match($tokens, '--color-signal:\s*[^;]+;').Value)