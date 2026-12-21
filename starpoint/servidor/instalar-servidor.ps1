# Instala o servidor do RemoteStarPoint (hbbs e hbbr do RustDesk Server) como servicos do Windows.
# Rodar no servidor, num PowerShell como Administrador:
#   powershell -ExecutionPolicy Bypass -File .\instalar-servidor.ps1
# -Remover tira os servicos e as regras de firewall, e mantem a pasta com a chave.
# Ate 2026-11 o servidor se chamava RemoteFix: este script tira os servicos RemoteFix-* e leva a pasta,
# com a chave, para o nome novo. Os apps nao percebem a troca, porque a chave e as portas sao as mesmas.
param([switch]$Remover)
$ErrorActionPreference = 'Stop'

$versao   = '1.1.16'
$sha256   = 'B865A3A62FC8755B45480C508F1C4871C3338590408DDA8C58C7E9C373B7ADB0'
$url      = "https://github.com/rustdesk/rustdesk-server/releases/download/$versao/rustdesk-server-windows-x86_64-unsigned.zip"
$pasta    = 'C:\RemoteStarPoint-Servidor'
$antiga   = 'C:\RemoteFix-Servidor'
$nomes    = 'hbbs', 'hbbr'   # hbbs primeiro: ele cria a chave que o hbbr le
# Chave publica gravada no app (rustdesk/src/common.rs). Com outra chave aqui, nenhum app instalado conecta.
$chaveApp = 'VtHHEQSjOLPicXrrCs8+l9hbKdtnVQuEXS2jDThXuA0='

$admin = [Security.Principal.WindowsBuiltInRole]::Administrator
if (-not ([Security.Principal.WindowsPrincipal][Security.Principal.WindowsIdentity]::GetCurrent()).IsInRole($admin)) {
    throw 'Rode este script num PowerShell aberto como Administrador.'
}

# NSSM: o da pasta (nova ou antiga) ou o que ja roda o Caddy. A copia fica numa pasta que o servico consegue ler.
function Find-Nssm {
    foreach ($p in (Join-Path $pasta 'nssm.exe'), (Join-Path $antiga 'nssm.exe')) { if (Test-Path $p) { return $p } }
    $p = (Get-Command nssm.exe -ErrorAction SilentlyContinue).Source
    if (-not $p) {
        $img = (Get-ItemProperty 'HKLM:\SYSTEM\CurrentControlSet\Services\IgnisCaddy' -ErrorAction SilentlyContinue).ImagePath
        if ($img) { $p = $img -replace '^"?([^"]+?\.exe)"?.*$', '$1' }
    }
    if (-not $p -or -not (Test-Path $p) -or (Split-Path $p -Leaf) -ne 'nssm.exe') {
        throw "NSSM nao encontrado (nem nas pastas do servidor, nem no PATH, nem pelo servico IgnisCaddy)."
    }
    return $p
}

function Remove-Servico($s) {
    if (Get-Service $s -ErrorAction SilentlyContinue) {
        $n = Find-Nssm
        & $n stop $s | Out-Null
        & $n remove $s confirm | Out-Null
    }
}

if ($Remover) {
    foreach ($n in $nomes) { Remove-Servico "RemoteStarPoint-$n"; Remove-Servico "RemoteFix-$n" }
    Get-NetFirewallRule -DisplayName 'RemoteStarPoint hbb*', 'RemoteFix hbb*' -ErrorAction SilentlyContinue | Remove-NetFirewallRule
    "Servicos e regras removidos. A pasta $pasta ficou, com a chave: apagar a chave desliga todos os apps."
    return
}

# Migracao do nome antigo: parar antes de mover, porque o hbbs segura o banco e o log abertos.
foreach ($n in $nomes) { Remove-Servico "RemoteFix-$n" }
Get-NetFirewallRule -DisplayName 'RemoteFix hbb*' -ErrorAction SilentlyContinue | Remove-NetFirewallRule
if ((Test-Path $antiga) -and -not (Test-Path $pasta)) {
    Start-Sleep -Seconds 2
    Move-Item $antiga $pasta
    "Pasta $antiga movida para $pasta, com a chave."
}
if ((Test-Path (Join-Path $antiga 'id_ed25519')) -and -not (Test-Path (Join-Path $pasta 'id_ed25519'))) {
    throw "A chave ficou em $antiga. Copie id_ed25519 e id_ed25519.pub para $pasta e rode de novo; sem ela, o hbbs criaria outra e os apps parariam."
}

$nssm = Join-Path $pasta 'nssm.exe'
$origem = if (Test-Path $nssm) { $null } else { Find-Nssm }

New-Item -ItemType Directory -Force $pasta, (Join-Path $pasta 'logs') | Out-Null
# A chave privada nasce aqui: so SYSTEM, Administradores e o LocalService (os servicos) acessam.
icacls $pasta /inheritance:r /grant:r '*S-1-5-18:(OI)(CI)F' '*S-1-5-32-544:(OI)(CI)F' '*S-1-5-19:(OI)(CI)M' | Out-Null
if ($origem) { Copy-Item $origem $nssm -Force }

[Net.ServicePointManager]::SecurityProtocol = [Net.SecurityProtocolType]::Tls12
$zip = Join-Path $env:TEMP "rustdesk-server-$versao.zip"
$tmp = Join-Path $env:TEMP "rustdesk-server-$versao"
Invoke-WebRequest $url -OutFile $zip -UseBasicParsing
if ((Get-FileHash $zip -Algorithm SHA256).Hash -ne $sha256) {
    Remove-Item $zip -Force
    throw 'O download nao bate com o hash esperado. Nada foi instalado.'
}
Expand-Archive $zip $tmp -Force

foreach ($n in $nomes) {
    $s = "RemoteStarPoint-$n"
    if (Get-Service $s -ErrorAction SilentlyContinue) { & $nssm stop $s | Out-Null }
    Copy-Item (Join-Path $tmp "x86_64\$n.exe") $pasta -Force
    if (-not (Get-Service $s -ErrorAction SilentlyContinue)) { & $nssm install $s (Join-Path $pasta "$n.exe") | Out-Null }
    $log = Join-Path $pasta "logs\$n.log"
    & $nssm set $s AppDirectory $pasta | Out-Null   # a chave id_ed25519 e o banco ficam aqui
    & $nssm set $s ObjectName 'NT AUTHORITY\LocalService' | Out-Null
    & $nssm set $s DisplayName "RemoteStarPoint $n" | Out-Null
    & $nssm set $s Start SERVICE_AUTO_START | Out-Null
    & $nssm set $s AppStdout $log | Out-Null
    & $nssm set $s AppStderr $log | Out-Null
    & $nssm set $s AppRotateFiles 1 | Out-Null
    & $nssm set $s AppRotateOnline 1 | Out-Null
    & $nssm set $s AppRotateBytes 10485760 | Out-Null
    Get-NetFirewallRule -DisplayName "RemoteStarPoint $n" -ErrorAction SilentlyContinue | Remove-NetFirewallRule
    New-NetFirewallRule -DisplayName "RemoteStarPoint $n" -Direction Inbound -Action Allow -Program (Join-Path $pasta "$n.exe") | Out-Null
    & $nssm start $s | Out-Null
    Start-Sleep -Seconds 2
}
Remove-Item $zip, $tmp -Recurse -Force

# Confere se as portas abriram antes de dar como pronto.
Start-Sleep -Seconds 2
$tcp = @(Get-NetTCPConnection -State Listen -ErrorAction SilentlyContinue | ForEach-Object LocalPort)
$falta = @(21115, 21116, 21117 | Where-Object { $tcp -notcontains $_ } | ForEach-Object { "TCP $_" })
if (-not (Get-NetUDPEndpoint -LocalPort 21116 -ErrorAction SilentlyContinue)) { $falta += 'UDP 21116' }
if ($falta) {
    Get-Content (Join-Path $pasta 'logs\*.log') -Tail 20 -ErrorAction SilentlyContinue
    throw "Os servicos subiram, mas estas portas nao estao abertas: $($falta -join ', ')."
}
foreach ($n in $nomes) {
    $conta = (Get-CimInstance Win32_Service -Filter "Name='RemoteStarPoint-$n'").StartName
    if ($conta -ne 'NT AUTHORITY\LocalService') { Write-Warning "RemoteStarPoint-$n roda como '$conta', e nao como LocalService." }
}
$chave = (Get-Content (Join-Path $pasta 'id_ed25519.pub') -Raw).Trim()
''
'Servidor do RemoteStarPoint no ar.'
"Chave publica: $chave"
if ($chave -ne $chaveApp) {
    Write-Warning "Esta chave nao e a gravada no app ($chaveApp). Os apps instalados nao vao conectar: mande esta chave para o Claude."
}
''
'No roteador, encaminhe para o IP deste servidor: TCP 21115, 21116 e 21117, e UDP 21116.'
