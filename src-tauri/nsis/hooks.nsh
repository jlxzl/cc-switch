; CC Switch NSIS 安装钩子
;
; 历史背景：
; 4.0.53 / 4.0.5501 起 tauri.conf.json 新增了 bundle.publisher = "CC Switch"，
; Tauri 内置 NSIS 模板的 MANUPRODUCTKEY 随之从 Software\ccswitch\CC Switch
; 变为 Software\CC Switch\CC Switch。
;
; 兼容性目标：
; 1. 从未写过新键的旧版（<= 4.0.4701）升级时，从旧键恢复用户原本的自定义安装目录，
;    避免自动更新或交互安装把非默认目录安装静默迁回 %LOCALAPPDATA%\CC Switch；
;    同时在交互安装取消/中止时回滚临时写入的新键，不留悬空记录；
; 2. 已因 4.0.53–4.0.5501 分裂出新旧两套目录的用户，再次更新时自动把仍指向旧目录的
;    桌面 / 开始菜单 / 任务栏快捷方式切到当前安装目录；若快捷方式写入失败则保留旧键以便重试；
; 3. 仅清理旧键中由 NSIS 写入的默认值，避免破坏 WiX/MSI 写入的 InstallDir 命名值。

; 记录是否在 .onGUIInit 中为 PageLeaveReinstall 临时写入了新键；安装未完成退出时在 .onGUIEnd 回滚
Var CC_Switch_MigratedRegInGuiInit
; 记录快捷方式迁移是否出现失败；任一失败则保留旧键默认值，待下次更新重试
Var CC_Switch_ShortcutMigrationFailed

; 去除路径变量末尾多余的反斜杠（保留盘符根目录如 C:\）
!macro CC_Switch_StripTrailingBackslash var
  Push $0
  Push $1
  ${Do}
    StrLen $0 ${var}
    ${If} $0 <= 3
      ${ExitDo}
    ${EndIf}
    StrCpy $1 ${var} 1 -1
    ${If} $1 != "\"
      ${ExitDo}
    ${EndIf}
    StrCpy ${var} ${var} -1
  ${Loop}
  Pop $1
  Pop $0
!macroend

; 检测命令行是否显式传入 /D=（结果存入 outVar："" 表示未传，非空表示显式传入）
!macro CC_Switch_HasExplicitInstallDir outVar
  ${StrLoc} ${outVar} $CMDLINE " /D=" ">"
!macroend

; 本文件由 Tauri NSIS 模板在顶部（!include MUI2.nsh 之后、MUI_PAGE_* 与 !define PRODUCTNAME 之前）
; 引入，因此在函数体里使用字面量注册表路径（与 src-tauri/wix/per-user-main.wxs 一致）。
!define MUI_CUSTOMFUNCTION_GUIINIT CC_Switch_OnGuiInit

Function CC_Switch_OnGuiInit
  Push $R6
  Push $R7
  Push $R8
  Push $R9

  StrCpy $CC_Switch_MigratedRegInGuiInit "0"
  ReadRegStr $R8 SHCTX "Software\CC Switch\CC Switch" ""
  ${If} $R8 == ""
    ReadRegStr $R9 SHCTX "Software\ccswitch\CC Switch" ""
    ${If} $R9 != ""
      !insertmacro CC_Switch_StripTrailingBackslash $R9
      ${If} ${FileExists} "$R9\cc-switch.exe"
        ; 仅当调用方未通过 /D= 显式指定目录，且仍停留在默认路径时恢复旧安装目录
        !insertmacro CC_Switch_HasExplicitInstallDir $R7
        ${If} $R7 == ""
        ${AndIf} $INSTDIR == "$LOCALAPPDATA\CC Switch"
          StrCpy $INSTDIR $R9
        ${EndIf}
        ; 仅当存在旧 NSIS 卸载注册项时，临时写入新键以便 PageLeaveReinstall 传入正确的 _?= 目录；
        ; 若用户取消或安装中途 Abort，由 .onGUIEnd 自动回滚，避免留下悬空记录或污染 MSI 环境。
        ReadRegStr $R6 SHCTX "Software\Microsoft\Windows\CurrentVersion\Uninstall\CC Switch" "UninstallString"
        ${If} $R6 != ""
          WriteRegStr SHCTX "Software\CC Switch\CC Switch" "" $R9
          StrCpy $CC_Switch_MigratedRegInGuiInit "1"
        ${EndIf}
      ${EndIf}
    ${EndIf}
  ${EndIf}

  Pop $R9
  Pop $R8
  Pop $R7
  Pop $R6
FunctionEnd

; 若 .onGUIInit 临时写入的新键尚未经由完整安装落盘（用户取消或中途 Abort），则回滚清理。
Function .onGUIEnd
  ${If} $CC_Switch_MigratedRegInGuiInit == "1"
    DeleteRegValue SHCTX "Software\CC Switch\CC Switch" ""
    DeleteRegKey /ifempty SHCTX "Software\CC Switch\CC Switch"
    DeleteRegKey /ifempty SHCTX "Software\CC Switch"
    StrCpy $CC_Switch_MigratedRegInGuiInit "0"
  ${EndIf}
FunctionEnd

; 若指定快捷方式仍指向旧安装目录的 exe，将其目标与工作目录更新到新安装目录。
; 严格检查 IPersistFile::Load 与 Save 的 HRESULT，避免加载失败时覆写破坏原快捷方式属性；
; 任一步失败即置 $CC_Switch_ShortcutMigrationFailed = "1"。
!macro CC_Switch_UpdateShortcutIfMatches shortcut oldTarget newTarget newWorkDir
  Push $0
  Push $1
  Push $2
  Push $3

  ${If} ${FileExists} "${shortcut}"
    !insertmacro IsShortcutTarget "${shortcut}" "${oldTarget}"
    Pop $0
    ${If} $0 = 1
      StrCpy $3 "0"
      !insertmacro ComHlpr_CreateInProcInstance ${CLSID_ShellLink} ${IID_IShellLink} r0 ""
      ${If} $0 P<> 0
        ${IUnknown::QueryInterface} $0 '("${IID_IPersistFile}",.r1)'
        ${If} $1 P<> 0
          ${IPersistFile::Load} $1 '("${shortcut}", ${STGM_READWRITE}) i.r2'
          ${If} $2 >= 0
            ${IShellLink::SetPath} $0 '(w "${newTarget}") i.r2'
            ${If} $2 >= 0
              ${IShellLink::SetWorkingDirectory} $0 '(w "${newWorkDir}") i.r2'
              ${If} $2 >= 0
                ${IPersistFile::Save} $1 '("${shortcut}",1) i.r2'
                ${If} $2 >= 0
                  StrCpy $3 "1"
                ${EndIf}
              ${EndIf}
            ${EndIf}
          ${EndIf}
          ${IUnknown::Release} $1 ""
        ${EndIf}
        ${IUnknown::Release} $0 ""
      ${EndIf}
      ${If} $3 != "1"
        StrCpy $CC_Switch_ShortcutMigrationFailed "1"
      ${EndIf}
    ${EndIf}
  ${EndIf}

  Pop $3
  Pop $2
  Pop $1
  Pop $0
!macroend

; 纯静默模式（/S）不触发 .onGUIInit，此处作为兜底恢复旧安装目录。
!macro NSIS_HOOK_PREINSTALL
  Push $R6
  Push $R7
  Push $R8
  Push $R9

  ReadRegStr $R8 SHCTX "${MANUPRODUCTKEY}" ""
  ${If} $R8 == ""
    ReadRegStr $R9 SHCTX "Software\ccswitch\${PRODUCTNAME}" ""
    ${If} $R9 != ""
      !insertmacro CC_Switch_StripTrailingBackslash $R9
      !insertmacro CC_Switch_HasExplicitInstallDir $R6
      ${If} $R6 == ""
      ${AndIf} $R9 != $INSTDIR
      ${AndIf} $INSTDIR == "$LOCALAPPDATA\${PRODUCTNAME}"
      ${AndIf} ${FileExists} "$R9\${MAINBINARYNAME}.exe"
        StrCpy $R7 $INSTDIR
        StrCpy $INSTDIR $R9
        SetOutPath $INSTDIR
        ; Section Install 首行 SetOutPath 可能刚创建了空目录，仅空目录时删掉
        RMDir "$R7"
      ${EndIf}
    ${EndIf}
  ${EndIf}

  Pop $R9
  Pop $R8
  Pop $R7
  Pop $R6
!macroend

!macro NSIS_HOOK_POSTINSTALL
  Push $R7
  Push $R8
  Push $R9

  ; 安装流程已完整落盘，清除 .onGUIInit 临时迁移标记，防止 .onGUIEnd 误回滚
  StrCpy $CC_Switch_MigratedRegInGuiInit "0"
  StrCpy $CC_Switch_ShortcutMigrationFailed "0"

  ReadRegStr $R9 SHCTX "Software\ccswitch\${PRODUCTNAME}" ""
  ${If} $R9 != ""
    !insertmacro CC_Switch_StripTrailingBackslash $R9
    StrCpy $R7 $INSTDIR
    !insertmacro CC_Switch_StripTrailingBackslash $R7

    ; 若先前升级已导致新旧两套目录并存，把仍指向旧目录的快捷方式迁移到本次安装目录
    ${If} $R9 != $R7
      !insertmacro CC_Switch_UpdateShortcutIfMatches "$DESKTOP\${PRODUCTNAME}.lnk" "$R9\${MAINBINARYNAME}.exe" "$R7\${MAINBINARYNAME}.exe" "$R7"
      !insertmacro CC_Switch_UpdateShortcutIfMatches "$SMPROGRAMS\${PRODUCTNAME}.lnk" "$R9\${MAINBINARYNAME}.exe" "$R7\${MAINBINARYNAME}.exe" "$R7"
      ${If} $AppStartMenuFolder != ""
        !insertmacro CC_Switch_UpdateShortcutIfMatches "$SMPROGRAMS\$AppStartMenuFolder\${PRODUCTNAME}.lnk" "$R9\${MAINBINARYNAME}.exe" "$R7\${MAINBINARYNAME}.exe" "$R7"
      ${EndIf}
      !insertmacro CC_Switch_UpdateShortcutIfMatches "$APPDATA\Microsoft\Internet Explorer\Quick Launch\User Pinned\TaskBar\${PRODUCTNAME}.lnk" "$R9\${MAINBINARYNAME}.exe" "$R7\${MAINBINARYNAME}.exe" "$R7"
    ${EndIf}

    ; 仅当快捷方式全部迁移成功（或无需迁移）时清理旧 NSIS 默认路径值；
    ; 若任一快捷方式因只读/占用迁移失败，则保留旧键待下次更新自动重试。
    ${If} $CC_Switch_ShortcutMigrationFailed != "1"
      DeleteRegValue SHCTX "Software\ccswitch\${PRODUCTNAME}" ""
      ReadRegStr $R8 SHCTX "Software\ccswitch\${PRODUCTNAME}" "InstallDir"
      ${If} $R8 == ""
        DeleteRegValue HKCU "Software\ccswitch\${PRODUCTNAME}" "Installer Language"
        DeleteRegKey /ifempty SHCTX "Software\ccswitch\${PRODUCTNAME}"
        DeleteRegKey /ifempty SHCTX "Software\ccswitch"
      ${EndIf}
    ${EndIf}
  ${EndIf}

  Pop $R9
  Pop $R8
  Pop $R7
!macroend
