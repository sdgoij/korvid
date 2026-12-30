# PowerShell completion for korvid.

$script:korvidCommands = @(
  'init', 'check', 'build', 'run', 'dev', 'test', 'import', 'install',
  'completions', 'lsp', 'doctor', 'clean', 'help', 'version'
)
$script:korvidTargets = @(
  'x86_64-pc-windows-msvc', 'x86_64-unknown-linux-gnu',
  'x86_64-apple-darwin', 'aarch64-apple-darwin'
)
$script:korvidTemplates = @('counter', 'typescript', 'react')
$script:korvidShells = @('bash', 'zsh', 'powershell')

Register-ArgumentCompleter -Native -CommandName korvid -ScriptBlock {
  param($wordToComplete, $commandAst, $cursorPosition)

  $elements = @($commandAst.CommandElements)
  $tokens = @()
  for ($i = 1; $i -lt $elements.Count; $i++) {
    $text = $elements[$i].Extent.Text
    if ($i -eq $elements.Count - 1 -and $text -eq $wordToComplete) {
      break
    }
    $tokens += $text
  }

  if ($tokens -contains '--') {
    return
  }

  $command = $null
  for ($i = 0; $i -lt $tokens.Count; $i++) {
    if (-not $tokens[$i].StartsWith('-')) {
      $command = $tokens[$i]
      break
    }
  }
  $previous = if ($tokens.Count -gt 0) { $tokens[$tokens.Count - 1] } else { $null }

  $candidates = @()
  $files = $false

  if ($previous -eq '--template') {
    $candidates = $script:korvidTemplates
  } elseif ($previous -eq '--profile') {
    $candidates = @('dev', 'release')
  } elseif ($previous -eq '--target') {
    $candidates = $script:korvidTargets
  } elseif ($previous -in @('--out', '--macos-entitlements', '--windows-certificate')) {
    $files = $true
  } elseif ($previous -in @('--macos-identity', '--windows-timestamp-url', '--filter')) {
    # Free-form values.
  } elseif ($null -eq $command) {
    if ($wordToComplete.StartsWith('-')) {
      $candidates = @('--help', '--version')
    } else {
      $candidates = $script:korvidCommands
    }
  } else {
    switch ($command) {
      'init' {
        if ($wordToComplete.StartsWith('-')) { $candidates = @('--template') } else { $files = $true }
      }
      'check' { $candidates = @('--target') }
      'build' {
        $candidates = @(
          '--target', '--out', '--profile', '--macos-identity', '--macos-entitlements',
          '--windows-certificate', '--windows-timestamp-url', '--quiet'
        )
      }
      'run' { $candidates = @('--quiet', '--dynamic-plugin', '--') }
      'dev' { $candidates = @('--no-watch', '--quiet', '--dynamic-plugin') }
      'test' { $candidates = @('--quiet', '--filter') }
      'import' { $candidates = @('package.json', '--dry-run', '--overwrite') }
      'install' { $candidates = @('--offline', '--target', '--all-targets') }
      'clean' { $candidates = @('--yes', '-y') }
      'completions' { $candidates = @('bash', 'zsh', 'powershell', '--print') }
      'lsp' { $candidates = @('--stdio') }
      'help' { $candidates = $script:korvidCommands }
      default { $candidates = @() }
    }
  }

  if ($files) {
    Get-ChildItem -Path "$wordToComplete*" -ErrorAction SilentlyContinue | ForEach-Object {
      $value = $_.FullName
      [System.Management.Automation.CompletionResult]::new($value, $_.Name, 'ProviderItem', $value)
    }
    return
  }

  $candidates | Where-Object { $_ -like "$wordToComplete*" } | ForEach-Object {
    [System.Management.Automation.CompletionResult]::new($_, $_, 'ParameterValue', $_)
  }
}
