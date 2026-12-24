using System;
using System.Runtime.InteropServices;

static class CursorDriver {
    [DllImport("user32.dll", SetLastError = true)]
    static extern bool SetCursorPos(int x, int y);

    static int Main(string[] args) {
        if (args.Length < 2) return 2;
        int x = int.Parse(args[0]);
        int y = int.Parse(args[1]);
        bool ok = SetCursorPos(x, y);
        Console.WriteLine("SetCursorPos " + x + "," + y + " ok=" + ok + " err=" + Marshal.GetLastWin32Error());
        return ok ? 0 : 1;
    }
}