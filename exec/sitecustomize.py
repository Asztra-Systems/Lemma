"""A part of Lemma, not of Python. The packages of a program are in no site directory, so another Python that it starts would
not find them. Lemma sets PYTHON_PACKAGES for those only, see src/compute/run.py. And what `multiprocessing` and `asyncio` need
to talk with another Python, and the folders of `tempfile`, have to be theirs in the sandbox."""
import _winapi, os, site, sys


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


def pipes():
    """Windows gives a named pipe in a sandbox to the user, and a program in there is not the user, see exec/src/key.rs. Then
    nobody could open one. So each gets the same list as everything else that this process makes, and a name for the sandbox."""
    make, open_one, wait = _winapi.CreateNamedPipe, _winapi.CreateFile, _winapi.WaitNamedPipe
    start, kept = "\\\\.\\pipe\\", []

    def named(name):
        rest = name[len(start):]
        is_other = name[: len(start)].lower() != start or rest[:6].lower() == "local\\"
        return name if is_other else f"{start}LOCAL\\{rest}"

    def own():
        import ctypes

        if not kept:
            windows, size, token = ctypes.WinDLL("advapi32"), ctypes.c_ulong(), ctypes.c_void_p()
            asked = 6, None, 0, ctypes.byref(size)  # TokenDefaultDacl
            if not windows.OpenProcessToken(ctypes.c_void_p(-1), 8, ctypes.byref(token)):
                return 0
            windows.GetTokenInformation(token, *asked)
            told = (ctypes.c_void_p * (size.value // 8 + 1))()
            is_told = windows.GetTokenInformation(token, 6, told, size, ctypes.byref(size))
            _winapi.CloseHandle(token.value)
            about = (ctypes.c_void_p * 5)()
            if not is_told or not windows.InitializeSecurityDescriptor(about, 1):
                return 0
            windows.SetSecurityDescriptorDacl(about, 1, ctypes.c_void_p(told[0]), 0)
            kept.extend([(ctypes.c_void_p * 3)(24, ctypes.addressof(about), 0), about, told])
        return ctypes.addressof(kept[0])

    def make_own(name, *more):
        *more, attributes = more
        return make(named(name), *more, attributes or own())

    _winapi.CreateNamedPipe = make_own
    _winapi.CreateFile = lambda name, *more: open_one(named(name), *more)
    _winapi.WaitNamedPipe = lambda name, *more: wait(named(name), *more)


def folders():
    """Python gives a folder that is for nobody else, such as those of `tempfile`, to the user as well, and then the program
    could not open it. Here it gets the same list as every other one, because nobody else can open any of them anyway."""
    make = os.mkdir

    def make_own(path, mode=0o777, *, dir_fd=None):
        return make(path, 0o777 if mode == 0o700 else mode, dir_fd=dir_fd)

    os.mkdir = make_own


pipes()
folders()
# A package can have a module that Python would otherwise run whenever it starts, whether anybody wants it or not.
site.ENABLE_USER_SITE = False
use([folder for folder in os.environ.get("PYTHON_PACKAGES", "").split(os.pathsep) if folder])
