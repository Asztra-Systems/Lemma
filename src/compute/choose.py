"""Has pip choose versions that go together. It reads what the index says about packages. It keeps, builds and runs none."""
import os, runpy, sys

wheel, files, *words = sys.argv[1:]
sys.stderr = sys.stdout
# It has the network and the rights of the user, so it takes modules from nowhere but its own Python.
own = os.path.dirname(sys.executable) + os.sep
sys.path[:] = [wheel, *(folder for folder in sys.path if folder.startswith(own))]
sys.argv[:] = ["pip", *words]

from pip._internal.exceptions import InstallationError
from pip._internal.network.session import PipSession
from pip._internal.resolution.resolvelib.factory import Factory


def keep(kind, name, link, *places):
    """The index says where a file is, and a package what it needs. Neither may lead pip to any other place."""
    does = getattr(kind, name)

    def checked(self, one, *more, **named):
        if not link(one).startswith(places):
            raise InstallationError("Something of this is not at the index.")
        return does(self, one, *more, **named)

    setattr(kind, name, checked)


# Every request goes through this, also after a redirect. A link to a file or a share of this computer does not.
keep(PipSession, "send", lambda request: request.url, words[words.index("--index-url") + 1], files)
# Without a hash of the index, pip would name the one of whatever it has got.
keep(Factory, "_make_base_candidate_from_link", lambda link: link.url if link.hash_name == "sha256" else "", files)
runpy.run_module("pip", run_name="__main__", alter_sys=True)
