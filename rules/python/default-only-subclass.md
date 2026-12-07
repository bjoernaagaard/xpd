Subclasses that add no behavior and exist only to set default attributes or forward fixed arguments to `super().__init__(...)` add indirection without a distinct abstraction.

## What the rule reports

Reports undecorated single-inheritance Python classes whose body consists exclusively of unannotated class attribute default assignments (excluding ORM/Pydantic/Marshmallow/DSPy field descriptors) and/or an `__init__` method that only calls `super().__init__(...)`. Schema, enum, exception, protocol, ABC, mixin, dataclass, `TypedDict`, `NamedTuple`, and `BaseModel` subclasses are excluded.

## How to fix it

Instantiate the base class directly with the required arguments (or pass a shared configuration value) and delete the wrapper subclass. Run `xpd check --plan --format json` to inspect the structured `RefactorBrief` plan.
