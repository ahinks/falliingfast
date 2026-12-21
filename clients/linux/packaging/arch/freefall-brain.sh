#!/bin/sh
# The Falling Fast brain's command line: freefall-brain serve | doctor | run | models | mcp | update ...
# Runs on Falling Fast's own Python under /opt/freefall, isolated from the user's
# site-packages. FREEFALL_PREFIX is for the package's own tests only.
export PYTHONNOUSERSITE=1
exec "${FREEFALL_PREFIX:-}/opt/freefall/python/bin/python3" -I -B -c \
  'import sys; from freefall.cli import main; sys.argv[0] = "freefall-brain"; sys.exit(main())' "$@"
