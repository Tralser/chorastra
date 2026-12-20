"""Entry point for `python -m chorastra` and the `chorastra` command.

`chorastra statusline claude` runs on every Claude Code refresh and must answer in well under 100 ms, so it is handled
here before the full command-line interface (and everything it imports) is loaded.
"""
import sys


def _is_statusline(args: list) -> bool:
    words = [a for a in args if not a.startswith("-")]
    flags = [a for a in args if a.startswith("-")]
    return words == ["statusline", "claude"] and set(flags) <= {"--plain"}


def main(argv=None):
    args = sys.argv[1:] if argv is None else list(argv)
    if _is_statusline(args):
        try:
            from .statusline import run
            return run(plain="--plain" in args)
        except BaseException:       # a status line must never fail
            print("Chorastra")
            return 0
    from .cli import main as cli_main
    return cli_main(argv)


if __name__ == "__main__":
    sys.exit(main())
