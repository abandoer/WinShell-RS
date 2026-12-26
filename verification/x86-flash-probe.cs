using System;
using System.IO;
using System.Runtime.InteropServices;
using System.Windows.Forms;

static class X86FlashProbe {
    sealed class NoActivateForm : Form {
        protected override bool ShowWithoutActivation {
            get { return true; }
        }
    }
    [StructLayout(LayoutKind.Sequential)]
    struct FLASHWINFO {
        public uint cbSize;
        public IntPtr hwnd;
        public uint dwFlags;
        public uint uCount;
        public uint dwTimeout;
    }
    [DllImport("user32.dll")]
    static extern bool FlashWindowEx(ref FLASHWINFO info);
    [DllImport("kernel32.dll")]
    static extern bool IsWow64Process(IntPtr process, out bool wow64);
    [DllImport("user32.dll")]
    static extern bool SetForegroundWindow(IntPtr hwnd);

    static string logPath;
    static IntPtr focusAnchor = IntPtr.Zero;
    static void Log(string line) {
        try { File.AppendAllText(logPath, DateTime.Now.ToString("HH:mm:ss.fff") + " " + line + "\r\n"); } catch { }
    }

    [STAThread]
    static void Main(string[] args) {
        logPath = args.Length > 0 ? args[0] : Path.Combine(Path.GetTempPath(), "x86-flash-probe.log");
        if (args.Length > 1) {
            long hv;
            if (long.TryParse(args[1], out hv)) focusAnchor = new IntPtr(hv);
        }
        Application.EnableVisualStyles();
        bool wow64 = false;
        IsWow64Process(System.Diagnostics.Process.GetCurrentProcess().Handle, out wow64);
        Log("START pid=" + System.Diagnostics.Process.GetCurrentProcess().Id + " is64bit=" + Environment.Is64BitProcess + " wow64=" + wow64);

        Form form = new NoActivateForm();
        form.Text = "X86FlashProbe";
        form.StartPosition = FormStartPosition.Manual;
        form.Location = new System.Drawing.Point(160, 130);
        form.Size = new System.Drawing.Size(460, 260);
        form.BackColor = System.Drawing.Color.FromArgb(32, 110, 180);
        form.ShowInTaskbar = true;

        int calls = 0;
        Timer timer = new Timer();
        timer.Interval = 450;
        timer.Tick += delegate {
            calls++;
            FLASHWINFO info = new FLASHWINFO();
            info.cbSize = (uint)Marshal.SizeOf(typeof(FLASHWINFO));
            info.hwnd = form.Handle;
            info.dwFlags = 0x00000003u; // FLASHW_ALL
            info.uCount = 4;
            info.dwTimeout = 0;
            bool ok = FlashWindowEx(ref info);
            Log("FLASH_CALL n=" + calls + " hwnd=" + form.Handle.ToInt64() + " ok=" + ok);
            // Keep flashing in repeated bursts so the hidden-desktop sampler has
            // several on/off windows to observe, then stay alive for probes.
            if (calls == 3) {
                timer.Interval = 1200;
            }
        };
        form.Shown += delegate {
            Log("SHOWN hwnd=" + form.Handle.ToInt64());
            if (focusAnchor != IntPtr.Zero) {
                // Hand foreground to the anchor window from inside the newly
                // activated process so the probe counts as a background app
                // (foreground windows do not flash on Windows either).
                bool moved = SetForegroundWindow(focusAnchor);
                Log("FOCUS_ANCHOR hwnd=" + focusAnchor.ToInt64() + " ok=" + moved);
                System.Threading.Thread.Sleep(140);
            }
            timer.Start();
        };
        Application.Run(form);
    }
}