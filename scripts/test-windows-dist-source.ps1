$ErrorActionPreference = 'Stop'

function Invoke-Git {
    git @args
    if ($LASTEXITCODE -ne 0) { throw "git $args failed" }
}

$root = Join-Path ([System.IO.Path]::GetTempPath()) "windows-dist-source-$([guid]::NewGuid())"
$origin = Join-Path $root 'origin'
$build = Join-Path $root 'build'
$verify = Join-Path $PSScriptRoot 'verify-windows-dist-source.ps1'
$envNames = @('GITHUB_ENV', 'GITHUB_OUTPUT', 'GITHUB_REF', 'GITHUB_EVENT_NAME',
    'VORK_EVENT_COMMIT', 'VORK_SOURCE_SHA', 'VORK_WINDOWS_SIGNING')
$savedEnv = @{}
foreach ($name in $envNames) { $savedEnv[$name] = [Environment]::GetEnvironmentVariable($name) }

function Assert-Signing($Case, $Event, $Ref, $EventCommit, $BuildCommit, $Expected, [switch] $DefaultSource, [switch] $BrokenFetch) {
    # Each case starts with just the built commit, like actions/checkout at depth 1.
    Invoke-Git init -q $build
    Push-Location $build
    try {
        Invoke-Git remote add origin ([uri]::new($origin).AbsoluteUri)
        Invoke-Git fetch -q --depth=1 origin $BuildCommit
        Invoke-Git checkout -q --detach FETCH_HEAD
        $env:GITHUB_ENV = Join-Path $root 'env'
        $env:GITHUB_OUTPUT = Join-Path $root 'output'
        Set-Content $env:GITHUB_OUTPUT ''
        $env:GITHUB_REF = $Ref
        $env:GITHUB_EVENT_NAME = $Event
        $env:VORK_EVENT_COMMIT = $EventCommit
        $env:VORK_SOURCE_SHA = if ($DefaultSource) { '' } else { $BuildCommit }
        if ($BrokenFetch) {
            Invoke-Git remote set-url origin (Join-Path $root 'missing-origin')
            try {
                & $verify
                throw 'Broken history fetch succeeded'
            } catch {
                if ($_.Exception.Message -notlike 'Could not fetch the event commit history*') { throw }
            }
            if (Get-Content $env:GITHUB_OUTPUT) { throw 'Broken history fetch wrote qualification outputs' }
            Write-Output "PASS $Case"
            return
        }
        & $verify
        if ($LASTEXITCODE -ne 0) { throw "$Case exited with $LASTEXITCODE" }
        $output = Get-Content $env:GITHUB_OUTPUT
        if ($output -cnotcontains "commit=$BuildCommit" -or $output -cnotcontains "sign=$Expected") {
            throw "$Case expected commit=$BuildCommit and sign=$Expected, got $output"
        }
        Write-Output "PASS $Case"
    } finally {
        Pop-Location
        Remove-Item -Recurse -Force $build
    }
}

try {
    Invoke-Git init -q --initial-branch=main $origin
    Invoke-Git -C $origin config user.name 'Windows Dist Test'
    Invoke-Git -C $origin config user.email ('windows-dist' + '@' + 'example.invalid')
    Invoke-Git -C $origin config uploadpack.allowFilter true
    New-Item -ItemType Directory (Join-Path $origin 'dist') | Out-Null
    $policyPath = Join-Path $origin 'dist/release.json'
    Set-Content $policyPath '{"windows_fallback_version":"1.0.0"}'
    Invoke-Git -C $origin add dist/release.json
    Invoke-Git -C $origin commit -q -m Base
    $base = Invoke-Git -C $origin rev-parse HEAD
    Set-Content $policyPath '{}'
    Invoke-Git -C $origin commit -qa -m 'Main at dispatch'
    $main = Invoke-Git -C $origin rev-parse HEAD
    Invoke-Git -C $origin tag -a v1.0.0 -m Release $main
    Invoke-Git -C $origin checkout -q -b release/test $base
    Invoke-Git -C $origin commit -q --allow-empty -m 'Release branch head'
    $release = Invoke-Git -C $origin rev-parse HEAD
    # A commit can be reachable from current main and still have been off-main at dispatch.
    Invoke-Git -C $origin checkout -q main
    Invoke-Git -C $origin merge -q --no-ff -m 'Advance main after dispatch' $release

    $env:VORK_WINDOWS_SIGNING = 'on'
    Assert-Signing 'main head' workflow_dispatch refs/heads/main $main $main true -DefaultSource
    Assert-Signing 'historical main' workflow_dispatch refs/heads/main $main $base true
    Assert-Signing 'event history fetch failed' workflow_dispatch refs/heads/main $main $base false -BrokenFetch
    Assert-Signing 'off-main source' workflow_dispatch refs/heads/main $main $release false
    Assert-Signing 'tag match' push refs/tags/v1.0.0 $main $main true -DefaultSource
    Assert-Signing 'tag mismatch' workflow_dispatch refs/tags/v1.0.0 $main $base false
    Assert-Signing 'release head' workflow_dispatch refs/heads/release/test $release $release true
    Assert-Signing 'release ancestor' workflow_dispatch refs/heads/release/test $release $base false
    Assert-Signing 'ordinary branch' workflow_dispatch refs/heads/test $main $main false
    Assert-Signing 'disallowed event' pull_request refs/heads/main $main $main false
    $env:VORK_WINDOWS_SIGNING = 'off'
    Assert-Signing 'fallback allowed' push refs/tags/v1.0.0 $base $base false -DefaultSource
    Assert-Signing 'unsigned diagnostic tag dispatch' workflow_dispatch refs/tags/v1.0.0 $main $main false
    try {
        Assert-Signing 'unsigned version tag push' push refs/tags/v1.0.0 $main $main false -DefaultSource
        throw 'Unsigned version tag push succeeded'
    } catch {
        if ($_.Exception.Message -ne 'Version tag pushes require a signed Windows build or windows_fallback_version') { throw }
    }
    Assert-Signing 'signing disabled' workflow_dispatch refs/heads/main $main $main false
} finally {
    foreach ($name in $envNames) { [Environment]::SetEnvironmentVariable($name, $savedEnv[$name]) }
    Remove-Item -Recurse -Force $root
}
