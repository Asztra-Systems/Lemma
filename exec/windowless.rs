//! Stands in for the four libraries of Windows that show windows. These do not load in the sandbox, and it stays like that.
//! Matplotlib and Pillow can show windows besides what they are for, so they ask for these libraries, and without any they would not
//! load either. Everything in here fails, as it does in Windows where there is no desktop.
//!
//! `package.ps1` builds this once and gives it all four names. `sitecustomize.py` says when it is used.
#![no_std]

#[panic_handler]
fn panic(_: &core::panic::PanicInfo) -> ! {
    loop {}
}

#[link(name = "kernel32")]
unsafe extern "system" {
    fn SetLastError(code: u32);
}

const NOT_SUPPORTED: u32 = 50;
const NOT_IMPLEMENTED: u32 = 0x8000_4001;

// None of them looks at what it is given, and on x64 whoever calls takes that away again.
macro_rules! fail {
    ($with:expr; $($name:ident),* $(,)?) => { $(
        #[unsafe(no_mangle)]
        extern "system" fn $name() -> usize {
            unsafe { SetLastError(NOT_SUPPORTED) };
            $with as usize
        }
    )* };
}

// user32
#[rustfmt::skip]
fail!(0;
    BeginPaint, CloseClipboard, CreateWindowExA, DefWindowProcA, DispatchMessageA, EndPaint, EnumClipboardFormats, FillRect,
    GetClientRect, GetClipboardData, GetDC, GetForegroundWindow, GetMessageA, GetSystemMetrics, GetWindowLongPtrA, GetWindowRect,
    InvalidateRect, LoadCursorA, LoadIconA, OpenClipboard, RegisterClassA, RegisterClipboardFormatA, ReleaseDC, SetForegroundWindow,
    SetProcessDPIAware, SetWindowLongPtrA, ShowWindow, TranslateMessage,
);
// gdi32
#[rustfmt::skip]
fail!(0;
    BitBlt, CreateCompatibleBitmap, CreateCompatibleDC, CreateDCA, CreateDIBSection, CreatePalette, DeleteDC, DeleteEnhMetaFile,
    DeleteObject, EnumEnhMetaFile, GdiFlush, GetDIBits, GetDeviceCaps, GetICMProfileA, GetStockObject, GetSystemPaletteEntries,
    PlayEnhMetaFileRecord, RealizePalette, SelectObject, SelectPalette, SetDIBColorTable, SetEnhMetaFileBits, SetWinMetaFileBits,
    StretchBlt, StretchDIBits,
);
// shell32
fail!(NOT_IMPLEMENTED; GetCurrentProcessExplicitAppUserModelID, SetCurrentProcessExplicitAppUserModelID);
// ole32. The real one of this is in combase, which loads.
core::arch::global_asm!(
    ".section .drectve,\"yni\"",
    ".ascii \" /EXPORT:CoTaskMemFree=combase.CoTaskMemFree \"",
    ".text"
);
