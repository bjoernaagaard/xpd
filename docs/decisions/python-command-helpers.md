# Keep Python command helpers within their process boundaries

Status. Accepted.

`xpd equiv` runs each input script in a separate process. The child serializes its `result` or error to a file, and the parent reads only the file it assigned that child. Pickle lets it transfer the same result types the single-process comparison supported. The comparison handles library-specific errors at its boundary and reports them as comparison failures.

The index builder checks its Griffe version before importing the build dependency so it can print the exact install command when the dependency is missing. It treats failures to read `__all__` statically as computed exports. It tracks names from wildcard imports because a re-export such as `from .lobpcg import *` can bind a name over its submodule.

Consequences. The CLI runs the embedded profile helper with the project's Python, so it can report missing optional reader dependencies and distinguish those from unreadable input. It leaves the distinct count empty for an unhashable column value. The same threshold of three columns controls when matching headers are reported and how many names appear in the report.

Evidence. See `py/equiv.py`, `py/index.py`, `py/profile.py` and `src/cli.rs`.
