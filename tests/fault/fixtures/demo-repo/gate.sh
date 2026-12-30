#!/bin/sh
# The project's declared gate: one command, non-zero exit means red.
set -e
python3 -m unittest -v test_calc
