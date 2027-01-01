; The installer of Lemma for one user, without the rights of an administrator. build.ps1 calls this and says what goes in.
;
; /S installs without a question, and then /D=C:\SOME\FOLDER, as the last word and without quotes, chooses another folder.
; /NOPATH leaves the PATH alone, and /STARTMENU adds an entry to the Start menu.
; If this was made with terms that people have to agree to, /S needs /ACCEPTTERMS the first time and whenever they have changed.
;
; Exit codes: 0 done, 1 cancelled, 2 not possible, 3 Lemma is running, 4 the terms were not agreed to. After anything but 0, what was there before is there still.

Unicode true
!include MUI2.nsh
!include FileFunc.nsh
!include LogicLib.nsh
!include Sections.nsh
!include TextFunc.nsh
!include WinMessages.nsh
!include WinVer.nsh
!include WordFunc.nsh
!include x64.nsh

; VERSION, PAYLOAD (a folder with bin, licenses and README.md), LISTS (bin.txt and licenses.txt say what is in those two), KILOBYTES,
; PROGRAM (what lemma.exe says of its version) and OUTPUT come from build.ps1. TERMS and TERMS_SUM are only there if somebody has to agree to
; something: the text and its SHA-256. For its tests, TRIAL names another place in the registry. Nothing of the user
; changes then.
!ifdef TRIAL
    !define ENVIRONMENT "${TRIAL}\Environment"
    !define REGISTRATION "${TRIAL}\Uninstall\Lemma"
    !define ONE_AT_A_TIME "Local\LemmaSetupTrial"
!else
    !define ENVIRONMENT "Environment"
    !define REGISTRATION "Software\Microsoft\Windows\CurrentVersion\Uninstall\Lemma"
    !define ONE_AT_A_TIME "Local\LemmaSetup"
!endif
!define RUNNING "Lemma is running, or a terminal is in its folder. Close every Lemma first. Nothing has changed."

Name "Lemma"
OutFile "${OUTPUT}"
InstallDir "$LOCALAPPDATA\Programs\Lemma"
InstallDirRegKey HKCU "${REGISTRATION}" InstallLocation
RequestExecutionLevel user
SetCompressor /SOLID lzma
CRCCheck force
AllowSkipFiles off
ManifestDPIAware true
ManifestSupportedOS all
ShowInstDetails nevershow
ShowUninstDetails nevershow
BrandingText " "
VIProductVersion "${VERSION}.0"
VIAddVersionKey ProductName "Lemma"
VIAddVersionKey ProductVersion "${VERSION}"
VIAddVersionKey FileVersion "${VERSION}"
VIAddVersionKey FileDescription "Lemma Setup"
VIAddVersionKey CompanyName "Asztra Systems"
VIAddVersionKey LegalCopyright "Apache License 2.0"
!ifdef SIGN
    !uninstfinalize '${SIGN} "%1"' = 0
    !finalize '${SIGN} "%1"' = 0
!endif

Var Before
Var Problem
Var Code
Var Folder
Var HasMenu
!ifdef TERMS
    Var HasAgreed
!endif

!include path.nsh

!define MUI_ABORTWARNING
!define MUI_COMPONENTSPAGE_NODESC
!define MUI_COMPONENTSPAGE_TEXT_TOP "Lemma ${VERSION} is installed for you alone, in $INSTDIR. It needs nothing else on this computer. Your conversations, keys and files stay where they are."
!define MUI_COMPONENTSPAGE_TEXT_COMPLIST "Choose what you want:"
!define MUI_FINISHPAGE_TITLE "Lemma is installed"
!define MUI_FINISHPAGE_TEXT "Open a new terminal, go to a folder in which you want to work, and type:$\r$\n$\r$\n        lemma$\r$\n$\r$\nA terminal that is open already, also one inside of an editor, has to be opened again before it knows that word. An editor itself too."
!define MUI_FINISHPAGE_TEXT_LARGE
!ifdef TERMS
    !define MUI_PAGE_HEADER_TEXT "Terms for components of others"
    !define MUI_PAGE_HEADER_SUBTEXT "Lemma itself is open source. Some of its components come with terms of their own."
    !define MUI_LICENSEPAGE_TEXT_TOP "These terms are about the components that they name, and not about Lemma itself:"
    !define MUI_LICENSEPAGE_TEXT_BOTTOM "They stay in the folder licenses. An update only asks again if they have changed."
    !define MUI_LICENSEPAGE_CHECKBOX
    !define MUI_LICENSEPAGE_CHECKBOX_TEXT "I agree to these terms"
    !define MUI_PAGE_CUSTOMFUNCTION_PRE SkipTerms
    !insertmacro MUI_PAGE_LICENSE "${TERMS}"
!endif
!insertmacro MUI_PAGE_COMPONENTS
!insertmacro MUI_PAGE_INSTFILES
!insertmacro MUI_PAGE_FINISH
!define MUI_UNCONFIRMPAGE_TEXT_TOP "This removes the program. Your conversations, keys, packages and kept results stay in the folder Lemma of your local application data, and your own files are not touched."
!insertmacro MUI_UNPAGE_CONFIRM
!insertmacro MUI_UNPAGE_INSTFILES
!insertmacro MUI_LANGUAGE English

; Ends with a reason, and with a code for scripts.
!macro FAIL CODE TEXT
    StrCpy $Code ${CODE}
    StrCpy $Problem "${TEXT}"
    Call ${UN}Fail
!macroend
!macro LOOK_AT NAME
    ${If} ${FileExists} "$Folder\${NAME}"
        System::Call 'kernel32::CreateFileW(w "$Folder\${NAME}", i 0x40000000, i 7, p 0, i 3, i 0, p 0) p.r2'
        ${If} $2 P= -1
            StrCpy $0 1
        ${Else}
            System::Call 'kernel32::CloseHandle(p r2)'
        ${EndIf}
    ${EndIf}
!macroend
!macro COMMON_FUNCTIONS UN_
    !define UN "${UN_}"
Function ${UN}Fail
    SetErrorLevel $Code
    MessageBox MB_OK|MB_ICONSTOP "$Problem" /SD IDOK
    SetErrorLevel $Code
    Abort "$Problem"
FunctionEnd

Function ${UN}OneAtATime
    System::Call 'kernel32::CreateMutexW(p 0, i 1, w "${ONE_AT_A_TIME}") p.r0 ?e'
    Pop $0
    ${If} $0 = 183
        !insertmacro FAIL 2 "Another setup of Lemma is at work. Wait until it has finished."
    ${EndIf}
FunctionEnd

; Says in $0 whether a program in $Folder runs. Windows lets nobody open one for writing as long as it does. Nothing is written here.
Function ${UN}IsRunning
    StrCpy $0 0
    !insertmacro LOOK_AT "lemma.exe"
    !insertmacro LOOK_AT "exec\lemma-exec.exe"
    !insertmacro LOOK_AT "python\python.exe"
    !insertmacro LOOK_AT "sat\cadical.exe"
    !insertmacro LOOK_AT "sat\cake_lpr.exe"
FunctionEnd

; Moves the folder bin out of the way, as a whole. Windows would allow that while a program in there runs, and that one would then find
; parts of another version. So nothing moves before all of them have ended, and if one has just started, it all goes back.
Function ${UN}MoveAway
    SetOutPath $TEMP
    ${Do}
        ${ForEach} $1 1 8 + 1
            StrCpy $Folder "$INSTDIR\bin"
            Call ${UN}IsRunning
            ${If} $0 = 0
                ClearErrors
                Rename "$INSTDIR\bin" "$INSTDIR\previous"
                ${IfNot} ${Errors}
                    StrCpy $Folder "$INSTDIR\previous"
                    Call ${UN}IsRunning
                    ${If} $0 = 0
                        Return
                    ${EndIf}
                    Rename "$INSTDIR\previous" "$INSTDIR\bin"
                ${EndIf}
            ${EndIf}
            Sleep 250
        ${Next}
        ${IfNot} ${Cmd} 'MessageBox MB_RETRYCANCEL|MB_ICONEXCLAMATION "${RUNNING}" /SD IDCANCEL IDRETRY'
            ${If} ${FileExists} "$INSTDIR\incoming\lemma-setup.txt"
                RMDir /r "$INSTDIR\incoming"
            ${EndIf}
            SetErrorLevel 3
            Abort "${RUNNING}"
        ${EndIf}
    ${Loop}
FunctionEnd

; Deletes what the list in $Folder names there, and the list. Whatever else somebody has put in there stays, with its folder.
Function ${UN}DeleteListed
    ClearErrors
    FileOpen $0 "$Folder\files.txt" r
    ${If} ${Errors}
        Return
    ${EndIf}
    ${Do}
        FileReadUTF16LE $0 $1
        ${If} ${Errors}
            ${Break}
        ${EndIf}
        ${TrimNewLines} "$1" $1
        StrCpy $2 $1 1
        StrCpy $3 $1 "" 2
        System::Call 'shlwapi::StrStrW(w "\$3\", w "\..\") p.r4'
        ${If} $4 P= 0
            ${If} $2 == "F"
                Delete "$Folder\$3"
            ${ElseIf} $2 == "D"
                RMDir "$Folder\$3"
            ${EndIf}
        ${EndIf}
        ClearErrors
    ${Loop}
    FileClose $0
    Delete "$Folder\files.txt"
    RMDir "$Folder"
    ClearErrors
FunctionEnd

; An installation that was interrupted between two steps is put right first.
Function ${UN}Recover
    ${If} ${FileExists} "$INSTDIR\previous\files.txt"
        ${If} ${FileExists} "$INSTDIR\bin\files.txt"
            StrCpy $Folder "$INSTDIR\previous"
            Call ${UN}DeleteListed
        ${Else}
            Rename "$INSTDIR\previous" "$INSTDIR\bin"
        ${EndIf}
    ${EndIf}
    ${If} ${FileExists} "$INSTDIR\incoming\lemma-setup.txt"
        RMDir /r "$INSTDIR\incoming"
    ${EndIf}
    ClearErrors
FunctionEnd

; If something is left of a folder that is not Lemma's, it gets a name that is in nobody's way.
Function ${UN}KeepRest
    ${If} ${FileExists} "$INSTDIR\previous\*.*"
        System::Call 'kernel32::GetTickCount() i.r0'
        Rename "$INSTDIR\previous" "$INSTDIR\kept-$0"
        ClearErrors
    ${EndIf}
FunctionEnd
    !undef UN
!macroend
!macro FAIL_HERE CODE TEXT
    !define UN ""
    !insertmacro FAIL ${CODE} "${TEXT}"
    !undef UN
!macroend
!macro UN_FAIL_HERE CODE TEXT
    !define UN "un."
    !insertmacro FAIL ${CODE} "${TEXT}"
    !undef UN
!macroend
!insertmacro COMMON_FUNCTIONS ""
!insertmacro COMMON_FUNCTIONS "un."

Section "Lemma" SectionLemma
    SectionIn RO
    Call Recover
    ; Everything arrives beside what is there, and is tried before it takes that place.
    ClearErrors
    CreateDirectory "$INSTDIR\incoming"
    FileOpen $0 "$INSTDIR\incoming\lemma-setup.txt" w
    FileWrite $0 "Setup of Lemma puts files here for a moment."
    FileClose $0
    SetOutPath "$INSTDIR\incoming"
    File /r "${PAYLOAD}\bin"
    File "/oname=bin\files.txt" "${LISTS}\bin.txt"
    SetOutPath $TEMP
    ${If} ${Errors}
        RMDir /r "$INSTDIR\incoming"
        RMDir "$INSTDIR"
        !insertmacro FAIL_HERE 2 "The files could not be written to $INSTDIR. Nothing has changed."
    ${EndIf}
    nsExec::ExecToStack '"$INSTDIR\incoming\bin\lemma.exe" --version'
    Pop $0
    Pop $1
    ${TrimNewLines} "$1" $1
    ${If} $1 != "lemma ${PROGRAM}"
        RMDir /r "$INSTDIR\incoming"
        RMDir "$INSTDIR"
        !insertmacro FAIL_HERE 2 "Windows does not let this Lemma start. Smart App Control or a virus scanner can be the reason. Nothing has changed."
    ${EndIf}

    ${If} ${FileExists} "$INSTDIR\bin\*.*"
        Call MoveAway
    ${EndIf}
    ${ForEach} $1 1 8 + 1
        ClearErrors
        Rename "$INSTDIR\incoming\bin" "$INSTDIR\bin"
        ${IfNot} ${Errors}
            ${Break}
        ${EndIf}
        Sleep 250
    ${Next}
    ${If} ${Errors}
        ${If} ${FileExists} "$INSTDIR\previous\files.txt"
            Rename "$INSTDIR\previous" "$INSTDIR\bin"
        ${EndIf}
        RMDir /r "$INSTDIR\incoming"
        !insertmacro FAIL_HERE 2 "The new files could not be put in their place. What was there before is there again."
    ${EndIf}

    ; From here on the new Lemma is there, and the rest only tells Windows about it.
    SetOutPath $INSTDIR
    File "${PAYLOAD}\README.md"
    StrCpy $Folder "$INSTDIR\licenses"
    Call DeleteListed
    SetOutPath $INSTDIR
    File /r "${PAYLOAD}\licenses"
    File "/oname=licenses\files.txt" "${LISTS}\licenses.txt"
    WriteUninstaller "$INSTDIR\uninstall.exe"
    WriteRegStr HKCU "${REGISTRATION}" DisplayName "Lemma"
    WriteRegStr HKCU "${REGISTRATION}" DisplayVersion "${VERSION}"
    WriteRegStr HKCU "${REGISTRATION}" Publisher "Asztra Systems"
    WriteRegStr HKCU "${REGISTRATION}" DisplayIcon "$INSTDIR\bin\lemma.exe"
    WriteRegStr HKCU "${REGISTRATION}" InstallLocation "$INSTDIR"
    WriteRegStr HKCU "${REGISTRATION}" URLInfoAbout "https://github.com/Asztra-Systems/Lemma"
    WriteRegStr HKCU "${REGISTRATION}" UninstallString '"$INSTDIR\uninstall.exe"'
    WriteRegStr HKCU "${REGISTRATION}" QuietUninstallString '"$INSTDIR\uninstall.exe" /S'
    !ifdef TERMS
        WriteRegStr HKCU "${REGISTRATION}" TermsAgreed "${TERMS_SUM}"
    !endif
    WriteRegDWORD HKCU "${REGISTRATION}" EstimatedSize ${KILOBYTES}
    WriteRegDWORD HKCU "${REGISTRATION}" NoModify 1
    WriteRegDWORD HKCU "${REGISTRATION}" NoRepair 1
    SetOutPath $TEMP
    StrCpy $Folder "$INSTDIR\previous"
    Call DeleteListed
    Call KeepRest
    RMDir /r "$INSTDIR\incoming"
SectionEnd

Section "Use the word lemma in every terminal (PATH)" SectionPath
    StrCpy $PathFolder "$INSTDIR\bin"
    Call PathAdd
    ${If} $PathAdded == ""
        MessageBox MB_OK|MB_ICONEXCLAMATION "Lemma is installed, but your PATH could not be changed. Start it as$\r$\n$\r$\n$INSTDIR\bin\lemma.exe" /SD IDOK
    ${ElseIf} $PathAdded > 0
        WriteRegStr HKCU "${REGISTRATION}" PathAdded $PathAdded
    ${EndIf}
    Call PathLook
    ${If} $PathOther != ""
        MessageBox MB_OK|MB_ICONEXCLAMATION "Lemma is installed, but in a terminal the word lemma starts another program, because that one comes first in your PATH:$\r$\n$\r$\n$PathOther$\r$\n$\r$\nRemove that one, or start this Lemma as$\r$\n$\r$\n$INSTDIR\bin\lemma.exe" /SD IDOK
    ${EndIf}
SectionEnd

Section /o "Add it to the Start menu" SectionMenu
    CreateShortcut "$SMPROGRAMS\Lemma.lnk" "$INSTDIR\bin\lemma.exe"
    WriteRegStr HKCU "${REGISTRATION}" StartMenu "$SMPROGRAMS\Lemma.lnk"
SectionEnd

Function .onInit
    Call OneAtATime
    ${IfNot} ${AtLeastWin10}
        !insertmacro FAIL_HERE 2 "Lemma needs Windows 10 or 11."
    ${EndIf}
    ${IfNot} ${IsNativeAMD64}
    ${AndIfNot} ${IsNativeARM64}
        !insertmacro FAIL_HERE 2 "Lemma needs a 64-bit Windows."
    ${EndIf}
    ReadRegStr $Before HKCU "${REGISTRATION}" InstallLocation
    ReadRegStr $1 HKCU "${REGISTRATION}" DisplayVersion
    ${If} $Before != ""
    ${AndIf} $Before != $INSTDIR
    ${AndIf} ${FileExists} "$Before\bin\lemma.exe"
        !insertmacro FAIL_HERE 2 "Lemma is installed in $Before already. Remove it in the settings of Windows first, or install it there again."
    ${EndIf}
    ; Nothing of anybody else gets mixed with this, and nothing of it is ever deleted.
    ${If} $Before != $INSTDIR
    ${AndIfNot} ${FileExists} "$INSTDIR\bin\files.txt"
    ${AndIfNot} ${FileExists} "$INSTDIR\previous\files.txt"
    ${AndIfNot} ${FileExists} "$INSTDIR\incoming\lemma-setup.txt"
        ${If} ${FileExists} "$INSTDIR\bin\*.*"
        ${OrIf} ${FileExists} "$INSTDIR\licenses\*.*"
        ${OrIf} ${FileExists} "$INSTDIR\previous\*.*"
        ${OrIf} ${FileExists} "$INSTDIR\incoming\*.*"
        ${OrIf} ${FileExists} "$INSTDIR\README.md"
        ${OrIf} ${FileExists} "$INSTDIR\uninstall.exe"
            !insertmacro FAIL_HERE 2 "There are files in $INSTDIR that do not belong to Lemma and would be in its way. Nothing has changed."
        ${EndIf}
    ${EndIf}
    ${If} $1 != ""
    ${AndIf} ${FileExists} "$INSTDIR\bin\lemma.exe"
        ${VersionCompare} "$1" "${VERSION}" $0
        ${If} $0 = 1
            ${IfNot} ${Cmd} 'MessageBox MB_YESNO|MB_ICONEXCLAMATION|MB_DEFBUTTON2 "Lemma $1 is installed, and this is the older version ${VERSION}. It may not be able to read your conversations. Install it all the same?" /SD IDNO IDYES'
                SetErrorLevel 2
                Abort
            ${EndIf}
        ${EndIf}
    ${EndIf}
    ${GetParameters} $0
    ClearErrors
    ${GetOptions} $0 "/NOPATH" $1
    ${IfNot} ${Errors}
        !insertmacro UnselectSection ${SectionPath}
    ${EndIf}
    ClearErrors
    ${GetOptions} $0 "/STARTMENU" $1
    ${IfNot} ${Errors}
        !insertmacro SelectSection ${SectionMenu}
    ${EndIf}
    ClearErrors
    !ifdef TERMS
        ReadRegStr $1 HKCU "${REGISTRATION}" TermsAgreed
        ${If} $1 == "${TERMS_SUM}"
            StrCpy $HasAgreed 1
        ${EndIf}
        ClearErrors
        ${GetOptions} $0 "/ACCEPTTERMS" $1
        ${IfNot} ${Errors}
            StrCpy $HasAgreed 1
        ${EndIf}
        ClearErrors
        ${If} ${Silent}
        ${AndIf} $HasAgreed != 1
            !insertmacro FAIL_HERE 4 "Some components of Lemma have terms that you have to agree to. Start this without /S to read them, or add /ACCEPTTERMS if you have. Nothing has changed."
        ${EndIf}
    !endif
FunctionEnd

!ifdef TERMS
Function SkipTerms
    ${If} $HasAgreed == 1
        Abort
    ${EndIf}
FunctionEnd
!endif

Section Uninstall
    Call un.Recover
    ${If} ${FileExists} "$INSTDIR\bin\*.*"
        Call un.MoveAway
    ${EndIf}
    ReadRegStr $PathAdded HKCU "${REGISTRATION}" PathAdded
    ${If} $PathAdded != ""
        StrCpy $PathFolder "$INSTDIR\bin"
        Call un.PathRemove
    ${EndIf}
    ReadRegStr $HasMenu HKCU "${REGISTRATION}" StartMenu
    ${If} $HasMenu == "$SMPROGRAMS\Lemma.lnk"
        Delete "$SMPROGRAMS\Lemma.lnk"
    ${EndIf}
    StrCpy $Folder "$INSTDIR\previous"
    Call un.DeleteListed
    Call un.KeepRest
    StrCpy $Folder "$INSTDIR\licenses"
    Call un.DeleteListed
    Delete "$INSTDIR\README.md"
    DeleteRegKey HKCU "${REGISTRATION}"
    Delete "$INSTDIR\uninstall.exe"
    RMDir "$INSTDIR"
SectionEnd

Function un.onInit
    Call un.OneAtATime
    ${IfNot} ${FileExists} "$INSTDIR\bin\files.txt"
    ${AndIfNot} ${FileExists} "$INSTDIR\previous\files.txt"
        ReadRegStr $0 HKCU "${REGISTRATION}" InstallLocation
        ${If} $0 != $INSTDIR
            !insertmacro UN_FAIL_HERE 2 "There is no Lemma in $INSTDIR."
        ${EndIf}
    ${EndIf}
FunctionEnd
