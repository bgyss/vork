$ErrorActionPreference = 'Stop'

function Test-SigningEligibility([string] $Actual) {
    $ref = $env:GITHUB_REF
    $isMain = $ref -ceq 'refs/heads/main'
    $isRelease = $ref -cmatch '^refs/heads/release/[^/]+$'
    $isVersionTag = $ref -cmatch '^refs/tags/v[^/]*$'
    $isAllowedEvent = $env:GITHUB_EVENT_NAME -ceq 'workflow_dispatch' -or
        ($env:GITHUB_EVENT_NAME -ceq 'push' -and $isVersionTag)
    if ($env:VORK_WINDOWS_SIGNING -ne 'on' -or -not $isAllowedEvent -or
        -not ($isMain -or $isRelease -or $isVersionTag)) { return $false }

    $eventCommit = $env:VORK_EVENT_COMMIT
    if ($Actual -ceq $eventCommit) { return $true }
    if (-not $isMain) { return $false }

    # Checkout is shallow. Fetch history by immutable SHA, without downloading historical trees/blobs.
    $shallow = git rev-parse --is-shallow-repository
    if ($LASTEXITCODE -ne 0) { throw 'Could not check whether build history is shallow' }
    $historyOptions = @()
    if ($shallow -eq 'true') { $historyOptions += '--unshallow' }
    git fetch --quiet --no-tags --filter=tree:0 @historyOptions origin $eventCommit | Out-Host
    if ($LASTEXITCODE -ne 0) {
        throw "Could not fetch the event commit history for $eventCommit (git exit $LASTEXITCODE)"
    }
    git merge-base --is-ancestor $Actual $eventCommit
    if ($LASTEXITCODE -gt 1) {
        throw "Could not verify main ancestry (git exit $LASTEXITCODE)"
    }
    return $LASTEXITCODE -eq 0
}

$actual = git rev-parse --verify HEAD
if ($LASTEXITCODE -ne 0) { throw 'Could not resolve the build commit' }
if ($env:VORK_SOURCE_SHA -and ($env:VORK_SOURCE_SHA -cnotmatch '^[0-9a-f]{40}$' -or $actual -cne $env:VORK_SOURCE_SHA)) {
    throw 'source commit mismatch'
}
if (-not $env:VORK_SOURCE_SHA -and $actual -cne $env:VORK_EVENT_COMMIT) {
    throw 'event commit mismatch'
}

$sign = Test-SigningEligibility $actual
if (-not $sign -and $env:GITHUB_EVENT_NAME -ceq 'push' -and $env:GITHUB_REF -clike 'refs/tags/v*') {
    $policyJson = git show "${env:VORK_EVENT_COMMIT}:dist/release.json"
    if ($LASTEXITCODE -ne 0) { throw 'Could not read release policy from the event commit' }
    $policy = ($policyJson -join [Environment]::NewLine) | ConvertFrom-Json -AsHashtable
    if (-not $policy.ContainsKey('windows_fallback_version')) {
        throw 'Version tag pushes require a signed Windows build or windows_fallback_version'
    }
}
"VORK_BUILD_COMMIT=$actual" >> $env:GITHUB_ENV
"commit=$actual" >> $env:GITHUB_OUTPUT
"sign=$($sign.ToString().ToLowerInvariant())" >> $env:GITHUB_OUTPUT
# Git returns 1 for an unrelated commit. The workflow step still succeeded.
exit 0
