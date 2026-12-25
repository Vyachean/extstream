"""Plain MAJOR.MINOR.PATCH validation shared by release and companion tooling.

Kept separate so companion_bundle and release can both import it without a cycle.
"""
import re


def version_number(value):
    if not re.fullmatch(r"(0|[1-9][0-9]*)\.(0|[1-9][0-9]*)\.(0|[1-9][0-9]*)", value):
        raise ValueError("Expected a plain MAJOR.MINOR.PATCH release version")
    return value
