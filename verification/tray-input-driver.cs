using System;
using System.Runtime.InteropServices;
using System.Threading;

static class TrayInputDriver {
    [DllImport("user32.dll")] static extern bool SetCursorPos(int x, int y);
    [DllImport("user32.dll")] static extern bool SetProcessDpiAwarenessContext(IntPtr value);
    [DllImport("user32.dll")] static extern void mouse_event(uint flags, uint dx, uint dy, uint data, UIntPtr extra);

    static void Move(int sx, int sy, int ex, int ey, int steps, int delayMs) {
        SetCursorPos(sx, sy);
        Thread.Sleep(140);
        mouse_event(0x0002u, 0, 0, 0, UIntPtr.Zero);
        Thread.Sleep(100);
        for (int i = 1; i <= steps; i++) {
            int x = sx + (ex - sx) * i / steps;
            int y = sy + (ey - sy) * i / steps;
            SetCursorPos(x, y);
            Thread.Sleep(delayMs);
        }
        Thread.Sleep(180);
        mouse_event(0x0004u, 0, 0, 0, UIntPtr.Zero);
        Thread.Sleep(120);
    }

    static void Main(string[] args) {
        SetProcessDpiAwarenessContext(new IntPtr(-4));
        if (args.Length >= 5 && args[0] == "drag") {
            Move(int.Parse(args[1]), int.Parse(args[2]), int.Parse(args[3]), int.Parse(args[4]), 14, 25);
        } else if (args.Length >= 3 && args[0] == "click") {
            SetCursorPos(int.Parse(args[1]), int.Parse(args[2]));
            Thread.Sleep(120);
            mouse_event(0x0002u, 0, 0, 0, UIntPtr.Zero);
            Thread.Sleep(80);
            mouse_event(0x0004u, 0, 0, 0, UIntPtr.Zero);
            Thread.Sleep(80);
        }
    }
}