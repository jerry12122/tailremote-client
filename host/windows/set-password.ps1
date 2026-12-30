# 單獨安裝的受控端沒有控制端介面，用這支設密碼並打開 IP 直連。
# 用法：powershell -ExecutionPolicy Bypass -File set-password.ps1
$ErrorActionPreference = 'Stop'
$key = Join-Path $env:ProgramData 'TailRemote\local.key'
if (!(Test-Path -LiteralPath $key)) { throw '找不到受控端。請先安裝，並用目前登入的帳號執行。' }

function Read-Plain($prompt) {
    $secure = Read-Host $prompt -AsSecureString
    (New-Object System.Net.NetworkCredential('', $secure)).Password
}
$password = Read-Plain '新密碼（8 到 128 個字元）'
if ($password -cne (Read-Plain '再輸入一次')) { throw '兩次輸入的密碼不一樣' }

$body = [Text.Encoding]::UTF8.GetBytes((@{ password = $password; enabled = $true } | ConvertTo-Json -Compress))
$headers = @{ 'X-TailRemote-Local' = (Get-Content -LiteralPath $key -Raw).Trim(); Origin = 'http://127.0.0.1:17581' }
try {
    $reply = Invoke-RestMethod -Method Post -Uri 'http://127.0.0.1:17581/api/direct' -Headers $headers -ContentType 'application/json' -Body $body
} catch {
    throw "設定失敗：$($_.ErrorDetails.Message) $($_.Exception.Message)"
}
'密碼已儲存。其他電腦可以用這些位址連線：'
$reply.addresses | ForEach-Object { "  $($_.url)" }
if ($reply.fingerprint) { "憑證指紋（第一次連線時核對）：$($reply.fingerprint)" }
