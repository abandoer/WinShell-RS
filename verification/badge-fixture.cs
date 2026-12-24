using System;
using System.Drawing;
using System.IO;
using System.Runtime.InteropServices;
using System.Windows.Forms;

static class BadgeProbe {
    const uint NIM_ADD = 0, NIM_MODIFY = 1;
    const uint NIF_ICON = 2, NIF_TIP = 4, NIF_INFO = 16;

    [StructLayout(LayoutKind.Sequential, CharSet = CharSet.Unicode)]
    struct NOTIFYICONDATAW {
        public int cbSize;
        public IntPtr hWnd;
        public uint uID;
        public uint uFlags;
        public uint uCallbackMessage;
        public IntPtr hIcon;
        [MarshalAs(UnmanagedType.ByValTStr, SizeConst = 128)] public string szTip;
        public uint dwState;
        public uint dwStateMask;
        [MarshalAs(UnmanagedType.ByValTStr, SizeConst = 256)] public string szInfo;
        public uint uVersion;
        [MarshalAs(UnmanagedType.ByValTStr, SizeConst = 64)] public string szInfoTitle;
        public uint dwInfoFlags;
        public Guid guidItem;
        public IntPtr hBalloonIcon;
    }

    [DllImport("shell32.dll", CharSet = CharSet.Unicode)]
    static extern bool Shell_NotifyIconW(uint message, ref NOTIFYICONDATAW data);

    static string logPath;
    static void Log(string text) { try { File.AppendAllText(logPath, text + "\r\n"); } catch { } }

    [STAThread]
    static void Main(string[] args) {
        logPath = args.Length > 0 ? args[0] : "badge-probe.log";
        Log("START pid=" + System.Diagnostics.Process.GetCurrentProcess().Id);
        var form = new Form();
        form.Text = "BadgeProbeApp";
        form.Width = 420; form.Height = 220;
        form.StartPosition = FormStartPosition.Manual;
        form.Location = new Point(500, 300);
        var label = new Label();
        label.Text = "WinShell badge probe";
        label.Dock = DockStyle.Fill;
        label.TextAlign = ContentAlignment.MiddleCenter;
        form.Controls.Add(label);

        IntPtr hIcon = IntPtr.Zero;
        NOTIFYICONDATAW nid = new NOTIFYICONDATAW();
        System.Windows.Forms.Timer timer = new System.Windows.Forms.Timer();
        timer.Interval = 1600;

        form.Shown += (s, e) => {
            Bitmap bmp = new Bitmap(32, 32);
            using (Graphics g = Graphics.FromImage(bmp)) g.Clear(Color.FromArgb(0, 170, 255));
            hIcon = bmp.GetHicon();
            nid.cbSize = Marshal.SizeOf(typeof(NOTIFYICONDATAW));
            nid.hWnd = form.Handle;
            nid.uID = 777;
            nid.uFlags = NIF_ICON | NIF_TIP;
            nid.hIcon = hIcon;
            nid.szTip = "BadgeProbe";
            nid.szInfo = "";
            nid.szInfoTitle = "";
            bool add = Shell_NotifyIconW(NIM_ADD, ref nid);
            Log("NIM_ADD=" + add + " hwnd=0x" + form.Handle.ToInt64().ToString("X"));
            timer.Start();
        };
        timer.Tick += (s, e) => {
            timer.Stop();
            NOTIFYICONDATAW info = new NOTIFYICONDATAW();
            info.cbSize = Marshal.SizeOf(typeof(NOTIFYICONDATAW));
            info.hWnd = form.Handle;
            info.uID = 777;
            info.uFlags = NIF_INFO;
            info.hIcon = hIcon;
            info.szTip = "BadgeProbe";
            info.szInfo = "这是一条测试通知";
            info.szInfoTitle = "徽章测试";
            info.dwInfoFlags = 1;
            bool ok = Shell_NotifyIconW(NIM_MODIFY, ref info);
            Log("NIM_MODIFY_INFO=" + ok);
        };
        Application.Run(form);
        Log("EXIT");
    }
}