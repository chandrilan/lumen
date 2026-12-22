# Bash completion for lumen
_lumen() {
  local cur prev
  COMPREPLY=()
  cur="${COMP_WORDS[COMP_CWORD]}"
  prev="${COMP_WORDS[COMP_CWORD-1]}"

  case "$prev" in
    -h|--help|-V|--version)
      return 0
      ;;
  esac

  if [[ "$cur" == -* ]]; then
    COMPREPLY=( $(compgen -W "-h --help -V --version" -- "$cur") )
    return 0
  fi

  COMPREPLY=( $(compgen -d -- "$cur") )
}
complete -o filenames -F _lumen lumen
