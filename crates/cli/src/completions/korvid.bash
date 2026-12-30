# Bash completion for korvid.

_korvid() {
  local cur prev
  COMPREPLY=()
  cur="${COMP_WORDS[COMP_CWORD]}"
  prev="${COMP_WORDS[COMP_CWORD-1]}"

  local commands="init check build run dev test import install completions lsp doctor clean help version"
  local targets="x86_64-pc-windows-msvc x86_64-unknown-linux-gnu x86_64-apple-darwin aarch64-apple-darwin"

  local cmd=""
  local i
  for ((i = 1; i < COMP_CWORD; i++)); do
    case "${COMP_WORDS[i]}" in
      -*) ;;
      *)
        cmd="${COMP_WORDS[i]}"
        break
        ;;
    esac
  done

  case "$prev" in
    --template)
      COMPREPLY=($(compgen -W "counter typescript react" -- "$cur"))
      return 0
      ;;
    --profile)
      COMPREPLY=($(compgen -W "dev release" -- "$cur"))
      return 0
      ;;
    --target)
      COMPREPLY=($(compgen -W "$targets" -- "$cur"))
      return 0
      ;;
    --out|--macos-entitlements|--windows-certificate)
      COMPREPLY=($(compgen -f -- "$cur"))
      return 0
      ;;
    --macos-identity|--windows-timestamp-url|--filter)
      return 0
      ;;
  esac

  case "$cmd" in
    "")
      if [[ "$cur" == -* ]]; then
        COMPREPLY=($(compgen -W "--help --version" -- "$cur"))
      else
        COMPREPLY=($(compgen -W "$commands" -- "$cur"))
      fi
      ;;
    init)
      if [[ "$cur" == -* ]]; then
        COMPREPLY=($(compgen -W "--template" -- "$cur"))
      else
        COMPREPLY=($(compgen -d -- "$cur"))
      fi
      ;;
    check)
      COMPREPLY=($(compgen -W "--target" -- "$cur"))
      ;;
    build)
      COMPREPLY=($(compgen -W "--target --out --profile --macos-identity --macos-entitlements --windows-certificate --windows-timestamp-url --quiet" -- "$cur"))
      ;;
    run)
      if [[ "$cur" == -* ]]; then
        COMPREPLY=($(compgen -W "--quiet --dynamic-plugin --" -- "$cur"))
      fi
      ;;
    dev)
      COMPREPLY=($(compgen -W "--no-watch --quiet --dynamic-plugin" -- "$cur"))
      ;;
    test)
      COMPREPLY=($(compgen -W "--quiet --filter" -- "$cur"))
      ;;
    import)
      COMPREPLY=($(compgen -W "package.json --dry-run --overwrite" -- "$cur"))
      ;;
    install)
      COMPREPLY=($(compgen -W "--offline --target --all-targets" -- "$cur"))
      ;;
    doctor)
      ;;
    clean)
      COMPREPLY=($(compgen -W "--yes -y" -- "$cur"))
      ;;
    completions)
      COMPREPLY=($(compgen -W "bash zsh powershell --print" -- "$cur"))
      ;;
    lsp)
      COMPREPLY=($(compgen -W "--stdio" -- "$cur"))
      ;;
    help)
      COMPREPLY=($(compgen -W "$commands" -- "$cur"))
      ;;
    version)
      ;;
  esac
}

complete -F _korvid korvid
