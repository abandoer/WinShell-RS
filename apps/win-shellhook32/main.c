/*
 * 32-bit companion process for WinShell's WH_SHELL attention bridge.
 *
 * A 64-bit process cannot install a WH_SHELL hook that is mapped into 32-bit
 * applications, and vice versa. win-shell-host.exe therefore starts this tiny
 * 32-bit helper next to itself. The helper loads win_shellhook32.dll, installs
 * its wh_shell_proc hook for the current desktop, and pumps messages until the
 * parent host exits. Every flash event the DLL observes is posted to the same
 * hidden Shell_TrayWnd protocol window the 64-bit host already owns, so both
 * architectures share one flash state and one UI.
 *
 * The helper creates no windows and no visible UI. It exits automatically when
 * the parent process exits (or when the host terminates its child handle during
 * shutdown), so no orphan process is left behind.
 */
#ifndef UNICODE
#define UNICODE
#endif
#ifndef _UNICODE
#define _UNICODE
#endif
#define WIN32_LEAN_AND_MEAN
#include <windows.h>
#include <shellapi.h>
#include <stdio.h>
#include <wchar.h>

static void optional_log(const wchar_t *text) {
    wchar_t path[MAX_PATH];
    DWORD n = GetEnvironmentVariableW(L"WINSHELL_HOOK32_LOG", path, MAX_PATH);
    if (n == 0 || n >= MAX_PATH) {
        return;
    }
    FILE *f = _wfopen(path, L"a, ccs=UTF-8");
    if (f) {
        fwprintf(f, L"pid=%lu %ls\n", (unsigned long)GetCurrentProcessId(), text);
        fclose(f);
    }
}

static DWORD parent_pid_from_cmdline(void) {
    int argc = 0;
    LPWSTR *argv = CommandLineToArgvW(GetCommandLineW(), &argc);
    DWORD pid = 0;
    if (!argv) {
        return 0;
    }
    for (int i = 1; i < argc; i++) {
        if (wcscmp(argv[i], L"--parent") == 0 && i + 1 < argc) {
            pid = (DWORD)wcstoul(argv[i + 1], NULL, 10);
            break;
        }
        if (wcsncmp(argv[i], L"--parent=", 9) == 0) {
            pid = (DWORD)wcstoul(argv[i] + 9, NULL, 10);
            break;
        }
    }
    LocalFree(argv);
    return pid;
}

static int pump_queued_messages(void) {
    MSG msg;
    while (PeekMessageW(&msg, NULL, 0, 0, PM_REMOVE)) {
        if (msg.message == WM_QUIT) {
            return 0;
        }
        TranslateMessage(&msg);
        DispatchMessageW(&msg);
    }
    return 1;
}

static int run(void) {
    DWORD parent_pid = parent_pid_from_cmdline();
    DWORD self_pid = GetCurrentProcessId();

    wchar_t exe_path[MAX_PATH];
    if (GetModuleFileNameW(NULL, exe_path, MAX_PATH) == 0) {
        optional_log(L"error: GetModuleFileNameW failed");
        return 2;
    }
    wchar_t *slash = wcsrchr(exe_path, L'\\');
    if (!slash) {
        optional_log(L"error: current exe path has no separator");
        return 2;
    }
    *(slash + 1) = L'\0';
    wchar_t dll_path[MAX_PATH];
    if (_snwprintf(dll_path, MAX_PATH, L"%swin_shellhook32.dll", exe_path) < 0) {
        optional_log(L"error: dll path too long");
        return 2;
    }
    if (GetFileAttributesW(dll_path) == INVALID_FILE_ATTRIBUTES) {
        wchar_t line[512];
        _snwprintf(line, 512, L"error: missing %ls", dll_path);
        optional_log(line);
        return 2;
    }

    HMODULE module = LoadLibraryW(dll_path);
    if (!module) {
        wchar_t line[256];
        _snwprintf(line, 256, L"error: LoadLibraryW failed code=%lu", (unsigned long)GetLastError());
        optional_log(line);
        return 2;
    }
    HOOKPROC proc = (HOOKPROC)(void *)GetProcAddress(module, "wh_shell_proc");
    if (!proc) {
        optional_log(L"error: GetProcAddress(wh_shell_proc) failed");
        FreeLibrary(module);
        return 2;
    }
    HHOOK hook = SetWindowsHookExW(WH_SHELL, proc, module, 0);
    if (!hook) {
        wchar_t line[256];
        _snwprintf(line, 256, L"error: SetWindowsHookExW(WH_SHELL) failed code=%lu",
                   (unsigned long)GetLastError());
        optional_log(line);
        FreeLibrary(module);
        return 2;
    }
    {
        wchar_t line[256];
        _snwprintf(line, 256, L"hook installed self=%lu parent=%lu hook=%p module=%p",
                   (unsigned long)self_pid, (unsigned long)parent_pid, (void *)hook, (void *)module);
        optional_log(line);
    }

    HANDLE parent = NULL;
    if (parent_pid != 0) {
        parent = OpenProcess(SYNCHRONIZE, FALSE, parent_pid);
    }
    if (parent) {
        for (;;) {
            DWORD wait = MsgWaitForMultipleObjects(1, &parent, FALSE, INFINITE, QS_ALLINPUT);
            if (wait == WAIT_OBJECT_0) {
                optional_log(L"parent exited; stopping");
                break;
            }
            if (wait == WAIT_OBJECT_0 + 1) {
                if (!pump_queued_messages()) {
                    break;
                }
            } else if (wait == WAIT_FAILED) {
                optional_log(L"error: MsgWaitForMultipleObjects failed; stopping");
                break;
            }
        }
        CloseHandle(parent);
    } else {
        optional_log(L"no parent handle; running standalone message loop");
        for (;;) {
            if (!pump_queued_messages()) {
                break;
            }
            DWORD wait = MsgWaitForMultipleObjects(0, NULL, FALSE, INFINITE, QS_ALLINPUT);
            if (wait == WAIT_FAILED) {
                break;
            }
        }
    }

    UnhookWindowsHookEx(hook);
    FreeLibrary(module);
    optional_log(L"stopped");
    return 0;
}

int WINAPI wWinMain(HINSTANCE instance, HINSTANCE prev, LPWSTR cmdline, int show) {
    (void)instance;
    (void)prev;
    (void)cmdline;
    (void)show;
    return run();
}