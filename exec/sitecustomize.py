"""A part of Lemma, not of Python. The packages of a program are in no site directory, so another Python that it starts would
not find them. Lemma sets PYTHON_PACKAGES for those only, see src/compute/run.py."""
import os, site, sys


def use(folders):
    """Lets this Python import what is in the folders of some packages."""
    sys.path += folders
    # The name of a package is the first part of the folder that Lemma has made for it.
    names = {os.path.basename(os.path.dirname(folder)).split("-")[0] for folder in folders}
    if names & {"matplotlib", "pillow"}:
        # They can also show windows, and nothing in here can. See exec/windowless.rs. This has to come before anybody asks for the
        # libraries of Windows with these names: once that has failed, nothing else gets their names in this process.
        import _ctypes

        for name in "user32", "gdi32", "shell32", "ole32":
            _ctypes.LoadLibrary(rf"{sys.base_prefix}\windowless\{name}.dll")


# A package can have a module that Python would otherwise run whenever it starts, whether anybody wants it or not.
site.ENABLE_USER_SITE = False
use([folder for folder in os.environ.get("PYTHON_PACKAGES", "").split(os.pathsep) if folder])
