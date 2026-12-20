"""Forward the legacy command to Chorastra."""
import sys


def main():
    from chorastra import messages
    from chorastra.__main__ import main as run

    print(messages.text("legacy_command_warning"), file=sys.stderr)
    return run()


if __name__ == "__main__":
    sys.exit(main())
