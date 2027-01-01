/* Both programs were written for Linux. With this they read and write the same bytes on Windows, and find the same
   files. Their own sources stay as they are. */
#include <fcntl.h>
#include <io.h>
#include <stdlib.h>

/* Windows would end a file at the first byte 26, and put a byte 13 before each byte 10 that is written. Then the two
   would not read the same formula, and a proof could be damaged. This runs before `main`, and so before either of them
   opens a file. */
__attribute__((constructor)) static void read_and_write_bytes(void) {
    _fmode = _O_BINARY;
    for (int file = 0; file < 3; file++) _setmode(file, _O_BINARY);
}

/* A manifest that asks for names in UTF-8. Without it a file is not found if its folder has a letter that the code page
   of the computer does not have, and the name of a user can have one. A manifest is a resource of the kind 24 with the
   number 1. One table for each of these and one for the language lead to it. */
__asm__(".section .rsrc, \"dr\"\n"
        ".long 0, 0, 0, 0x10000, 24, 0x80000018\n"
        ".long 0, 0, 0, 0x10000, 1, 0x80000030\n"
        ".long 0, 0, 0, 0x10000, 0, 0x48\n"
        ".rva 1f\n"
        ".long 2f - 1f, 0, 0\n"
        "1:\n"
        ".ascii \"<assembly xmlns='urn:schemas-microsoft-com:asm.v1' manifestVersion='1.0'>\"\n"
        ".ascii \"<application><windowsSettings>\"\n"
        ".ascii \"<activeCodePage xmlns='http://schemas.microsoft.com/SMI/2019/WindowsSettings'>\"\n"
        ".ascii \"UTF-8</activeCodePage>\"\n"
        ".ascii \"</windowsSettings></application></assembly>\"\n"
        "2:\n"
        ".text\n");
