#compdef korvid

if ! (( $+functions[compdef] )); then
  autoload -Uz compinit && compinit -i
fi

_korvid() {
  local -a commands
  commands=(
    'init:Scaffold a project'
    'check:Validate the project'
    'build:Build the app into an executable'
    'run:Run once from source'
    'dev:Run from source and reload on changes'
    'test:Run headless tests'
    'import:Merge package.json dependencies into korvid.toml'
    'install:Resolve dependencies and write korvid.lock'
    'doctor:Show versions, host target and embedded runners'
    'clean:Remove the target/korvid cache'
    'completions:Install shell completions'
    'lsp:Run the language server over stdio'
    'help:Show help'
    'version:Show the CLI version'
  )

  local state
  _arguments -C \
    '(-h --help)'{-h,--help}'[Show help]' \
    '(-V --version)'{-V,--version}'[Show the CLI version]' \
    '1:command:->command' \
    '*::argument:->arguments'

  case $state in
    command)
      _describe -t commands 'korvid command' commands
      ;;
    arguments)
      case $words[1] in
        init)
          _arguments \
            '--template[Project template]:template:(counter typescript react)' \
            '*:directory:_files -/'
          ;;
        check)
          _arguments \
            '--target[Target triple]:target:(x86_64-pc-windows-msvc x86_64-unknown-linux-gnu x86_64-apple-darwin aarch64-apple-darwin)'
          ;;
        build)
          _arguments \
            '--target[Target triple]:target:(x86_64-pc-windows-msvc x86_64-unknown-linux-gnu x86_64-apple-darwin aarch64-apple-darwin)' \
            '--out[Output path]:path:_files' \
            '--profile[Host plugin profile]:profile:(dev release)' \
            '--macos-identity[macOS signing identity]:identity:' \
            '--macos-entitlements[macOS entitlements plist]:path:_files' \
            '--windows-certificate[Windows Authenticode certificate]:path:_files' \
            '--windows-timestamp-url[Windows timestamp URL]:url:' \
            '--quiet[Suppress the build summary]'
          ;;
        run)
          _arguments \
            '--quiet[Suppress output]' \
            '--dynamic-plugin[Use a dynamic plugin host]'
          ;;
        dev)
          _arguments \
            '--no-watch[Do not watch for changes]' \
            '--quiet[Suppress output]' \
            '--dynamic-plugin[Use a dynamic plugin host]'
          ;;
        test)
          _arguments \
            '--quiet[Suppress output]' \
            '--filter[Filter tests by name or module path]:text:'
          ;;
        import)
          _arguments \
            '--dry-run[Print the merged manifest]' \
            '--overwrite[Overwrite conflicting dependency ranges]' \
            '1:target:(package.json)'
          ;;
        install)
          _arguments \
            '--offline[Use only cached metadata and the local store]' \
            '--all-targets[Select every platform branch]' \
            '--target[Target triple]:target:(x86_64-pc-windows-msvc x86_64-unknown-linux-gnu x86_64-apple-darwin aarch64-apple-darwin)'
          ;;
        doctor)
          ;;
        clean)
          _arguments \
            '--yes[Remove without asking]' \
            '-y[Remove without asking]'
          ;;
        completions)
          _arguments \
            '--print[Print the completion script instead of installing it]' \
            '1:shell:(bash zsh powershell)'
          ;;
        lsp)
          _arguments '--stdio[Communicate over stdin/stdout]'
          ;;
        help)
          _values 'command' init check build run dev test import install lsp doctor clean completions help version
          ;;
        version)
          ;;
      esac
      ;;
  esac
}

compdef _korvid korvid
