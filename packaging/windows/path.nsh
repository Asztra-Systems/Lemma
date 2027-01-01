; The PATH of the user, in the registry. It can be longer than a string of NSIS, which would cut it off without a word, so all of this
; works on memory of its own. What is there stays as it is: every entry, their order, references such as %USERPROFILE%, and whether
; Windows has to look for such references.
;
; These functions use $0 to $9 for themselves. What goes in and comes out has a name.

!define HKCU_ROOT 0x80000001
!define HKLM_ROOT 0x80000002
!define MACHINE_ENVIRONMENT "SYSTEM\CurrentControlSet\Control\Session Manager\Environment"
!define SEMICOLON 59
!define BACKSLASH 92

Var PathRoot
Var PathKey
Var PathFolder
; The address of ";" + the value + ";". 0 if there is no PATH, or none that could be read.
Var PathText
; REG_SZ is 1 and REG_EXPAND_SZ is 2. -1 if it cannot be read, and then nobody changes it.
Var PathType
Var PathAt
; What PathAdd has done: 1 if it was added, 2 if the value before ended with a semicolon, 0 if the folder was there already, and
; nothing if it could not be.
Var PathAdded
; The program that answers to `lemma` instead of this one.
Var PathOther

!macro PATH_FUNCTIONS UN

; Reads the value under PathRoot and PathKey.
Function ${UN}PathRead
    StrCpy $PathText 0
    StrCpy $PathType 2
    System::Call 'advapi32::RegOpenKeyExW(p $PathRoot, w "$PathKey", i 0, i 0x20019, *p .r1) i.r0'
    ${If} $0 = 2
        Return
    ${ElseIf} $0 <> 0
        StrCpy $PathType -1
        Return
    ${EndIf}
    System::Call 'advapi32::RegQueryValueExW(p r1, w "Path", p 0, *i .r2, p 0, *i .r3) i.r0'
    ${If} $0 = 0
        ; This memory is empty, so the text has an end even if the value has none. Room for two semicolons and that.
        IntOp $4 $3 + 10
        System::Alloc $4
        Pop $5
        IntPtrOp $6 $5 + 2
        System::Call 'advapi32::RegQueryValueExW(p r1, w "Path", p 0, *i .r2, p r6, *i r3) i.r0'
        ${If} $0 = 0
        ${AndIf} $2 >= 1
        ${AndIf} $2 <= 2
            System::Call '*$5(&i2 ${SEMICOLON})'
            System::Call 'kernel32::lstrlenW(p r5) i.r0'
            IntOp $0 $0 * 2
            IntPtrOp $6 $5 + $0
            System::Call '*$6(&i2 ${SEMICOLON})'
            StrCpy $PathText $5
            StrCpy $PathType $2
        ${Else}
            System::Free $5
            StrCpy $PathType -1
        ${EndIf}
    ${ElseIf} $0 <> 2
        StrCpy $PathType -1
    ${EndIf}
    System::Call 'advapi32::RegCloseKey(p r1)'
FunctionEnd

; Says in PathAt where PathFolder is an entry of PathText, or 0.
Function ${UN}PathFind
    StrCpy $PathAt 0
    ${If} $PathText P<> 0
        System::Call 'shlwapi::StrStrIW(p $PathText, w ";$PathFolder;") p.r0'
        ${If} $0 P= 0
            System::Call 'shlwapi::StrStrIW(p $PathText, w ";$PathFolder\;") p.r0'
        ${EndIf}
        StrCpy $PathAt $0
    ${EndIf}
FunctionEnd

; Writes the text at $7 as the PATH of the user. $0 is 0 if that has worked.
Function ${UN}PathWrite
    System::Call 'advapi32::RegCreateKeyExW(p ${HKCU_ROOT}, w "${ENVIRONMENT}", i 0, p 0, i 0, i 2, p 0, *p .r1, p 0) i.r0'
    ${If} $0 = 0
        System::Call 'kernel32::lstrlenW(p r7) i.r2'
        ${If} $2 = 0
            System::Call 'advapi32::RegDeleteValueW(p r1, w "Path") i.r0'
        ${Else}
            IntOp $2 $2 * 2
            IntOp $2 $2 + 2
            System::Call 'advapi32::RegSetValueExW(p r1, w "Path", i 0, i $PathType, p r7, i r2) i.r0'
        ${EndIf}
        System::Call 'advapi32::RegCloseKey(p r1)'
    ${EndIf}
    ${If} $0 = 0
        ; Every window hears of it, and then new terminals get it. Nobody waits for a program that hangs (2).
        System::Call 'user32::SendMessageTimeoutW(p ${HWND_BROADCAST}, i ${WM_SETTINGCHANGE}, p 0, w "Environment", i 2, i 1000, *p .r3)'
        StrCpy $0 0
    ${EndIf}
FunctionEnd
!macroend

; Has all references in PathText replaced by what they mean.
Function PathExpand
    System::Call 'kernel32::ExpandEnvironmentStringsW(p $PathText, p 0, i 0) i.r0'
    IntOp $1 $0 * 2
    IntOp $1 $1 + 4
    System::Alloc $1
    Pop $2
    System::Call 'kernel32::ExpandEnvironmentStringsW(p $PathText, p r2, i r0)'
    System::Free $PathText
    StrCpy $PathText $2
FunctionEnd

; Adds PathFolder at the end of the PATH of the user, unless it is there.
Function PathAdd
    StrCpy $PathRoot ${HKCU_ROOT}
    StrCpy $PathKey "${ENVIRONMENT}"
    StrCpy $PathAdded ""
    ; Somebody can have written the same folder in another way.
    Call PathRead
    ${If} $PathText P<> 0
        Call PathExpand
        Call PathFind
        System::Free $PathText
        ${If} $PathAt P<> 0
            StrCpy $PathAdded 0
            Return
        ${EndIf}
    ${EndIf}
    Call PathRead
    ${If} $PathType = -1
        Return
    ${EndIf}
    StrCpy $3 0
    ${If} $PathText P<> 0
        System::Call 'kernel32::lstrlenW(p $PathText) i.r3'
    ${EndIf}
    StrLen $4 $PathFolder
    IntOp $4 $4 + $3
    IntOp $4 $4 * 2
    IntOp $4 $4 + 8
    System::Alloc $4
    Pop $7
    StrCpy $8 1
    ${If} $3 > 2
        ; Without the semicolon in front. The one at the end is what it needs now, unless it had one of its own.
        IntPtrOp $5 $PathText + 2
        System::Call 'kernel32::lstrcpyW(p r7, p r5)'
        IntOp $6 $3 - 2
        IntOp $6 $6 * 2
        IntPtrOp $5 $PathText + $6
        System::Call '*$5(&i2 .r9)'
        ${If} $9 = ${SEMICOLON}
            StrCpy $8 2
            IntPtrOp $5 $7 + $6
            System::Call '*$5(&i2 0)'
        ${EndIf}
    ${EndIf}
    System::Call 'kernel32::lstrcatW(p r7, w "$PathFolder")'
    Call PathWrite
    ${If} $0 = 0
        StrCpy $PathAdded $8
    ${EndIf}
    System::Free $7
    ${If} $PathText P<> 0
        System::Free $PathText
    ${EndIf}
FunctionEnd

!macro PATH_LOOK ROOT KEY
    StrCpy $PathRoot ${ROOT}
    StrCpy $PathKey "${KEY}"
    Call PathRead
    ${If} $PathText P<> 0
        Call PathExpand
        Call PathSearch
        System::Free $PathText
    ${EndIf}
!macroend

; Says in PathOther whether new terminals find another `lemma` before the one in PathFolder. Windows looks at the PATH of the computer
; first and then at that of the user, and in each folder for these names in this order.
Function PathLook
    StrCpy $PathOther ""
    !insertmacro PATH_LOOK ${HKLM_ROOT} "${MACHINE_ENVIRONMENT}"
    ${If} $PathOther == ""
        !insertmacro PATH_LOOK ${HKCU_ROOT} "${ENVIRONMENT}"
    ${EndIf}
FunctionEnd

Function PathSearch
    ; One entry after the other. An entry that is too long for a string here cannot be a folder of this program.
    StrCpy $5 $PathText
    ${Do}
        IntPtrOp $5 $5 + 2
        System::Call 'shlwapi::StrChrW(p r5, i ${SEMICOLON}) p.r6'
        ${If} $6 P= 0
            ${Break}
        ${EndIf}
        IntPtrOp $7 $6 - $5
        IntOp $7 $7 / 2
        ${If} $7 > 0
        ${AndIf} $7 < 1000
            IntOp $7 $7 + 1
            System::Call 'kernel32::lstrcpynW(w .r8, p r5, i r7)'
            ${ForEach} $9 1 4 + 1
                ${Select} $9
                    ${Case} 1
                        StrCpy $4 "$8\lemma.com"
                    ${Case} 2
                        StrCpy $4 "$8\lemma.exe"
                    ${Case} 3
                        StrCpy $4 "$8\lemma.bat"
                    ${Case} 4
                        StrCpy $4 "$8\lemma.cmd"
                ${EndSelect}
                ${If} ${FileExists} "$4"
                    ${If} $8 != $PathFolder
                    ${AndIf} $8 != "$PathFolder\"
                        StrCpy $PathOther $4
                    ${EndIf}
                    Return
                ${EndIf}
            ${Next}
        ${EndIf}
        StrCpy $5 $6
    ${Loop}
FunctionEnd

; Takes PathFolder out again. PathAdded says how it got there. Nothing else changes.
Function un.PathRemove
    StrCpy $PathRoot ${HKCU_ROOT}
    StrCpy $PathKey "${ENVIRONMENT}"
    Call un.PathRead
    ${If} $PathText P= 0
        Return
    ${EndIf}
    Call un.PathFind
    ${If} $PathAt P<> 0
        StrLen $3 $PathFolder
        IntOp $3 $3 * 2
        ${If} $PathAdded = 2
            ; The semicolon before it was there before.
            IntPtrOp $4 $PathAt + 2
        ${Else}
            StrCpy $4 $PathAt
            IntOp $3 $3 + 2
        ${EndIf}
        IntPtrOp $5 $4 + $3
        System::Call '*$5(&i2 .r6)'
        ${If} $6 = ${BACKSLASH}
            IntPtrOp $5 $5 + 2
        ${EndIf}
        System::Call 'kernel32::lstrlenW(p r5) i.r6'
        IntOp $6 $6 * 2
        IntOp $6 $6 + 2
        System::Call 'kernel32::RtlMoveMemory(p r4, p r5, i r6)'
        ; Without the two that PathRead has put around it.
        System::Call 'kernel32::lstrlenW(p $PathText) i.r6'
        ${If} $6 > 1
            IntOp $6 $6 - 1
            IntOp $6 $6 * 2
            IntPtrOp $5 $PathText + $6
            System::Call '*$5(&i2 0)'
        ${EndIf}
        IntPtrOp $7 $PathText + 2
        Call un.PathWrite
    ${EndIf}
    System::Free $PathText
FunctionEnd

!insertmacro PATH_FUNCTIONS ""
!insertmacro PATH_FUNCTIONS "un."
