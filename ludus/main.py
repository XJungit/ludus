"""Entry point: python -m ludus.main [--gui | CLI args]."""
import sys

if __name__ == "__main__":
    if len(sys.argv) > 1 and sys.argv[1] == "--gui":
        from .ui.app import main
        main()
    else:
        from .cli import main
        raise SystemExit(main())
