"""Beta reaches back into alpha inside a function."""


class B:
    def make(self) -> object:
        from pkgcycle.alpha import A

        return A()
