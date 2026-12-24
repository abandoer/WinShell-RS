using System;
using System.Drawing;
using System.Drawing.Imaging;
using System.IO;
using System.Runtime.InteropServices;
using System.Threading;
using System.Windows.Forms;

static class TrayInteractionFixture {
    const int WM_APP = 0x8000;
    const int CALLBACK = WM_APP + 1;
    const uint NIM_ADD = 0;
    const uint NIM_MODIFY = 1;
    const uint NIM_DELETE = 2;
    const uint NIM_SETVERSION = 4;
    const uint NIF_MESSAGE = 1, NIF_ICON = 2, NIF_TIP = 4, NIF_INFO = 16;
    const int WM_LBUTTONDOWN = 0x0201, WM_LBUTTONUP = 0x0202, WM_LBUTTONDBLCLK = 0x0203;
    const int WM_RBUTTONDOWN = 0x0204, WM_RBUTTONUP = 0x0205, WM_CONTEXTMENU = 0x007B;
    const int NIN_SELECT = 0x0400;
    const uint FLASHW_ALL = 3;
    const uint FLASHW_TIMERNOFG = 12;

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

    [StructLayout(LayoutKind.Sequential)]
    struct FLASHWINFO {
        public uint cbSize;
        public IntPtr hwnd;
        public uint dwFlags;
        public uint uCount;
        public uint dwTimeout;
    }

    [DllImport("shell32.dll", CharSet = CharSet.Unicode)]
    static extern bool Shell_NotifyIconW(uint message, ref NOTIFYICONDATAW data);
    [DllImport("user32.dll")] static extern bool FlashWindowEx(ref FLASHWINFO pwfi);
    [DllImport("user32.dll")] static extern bool SetForegroundWindow(IntPtr hWnd);
    [DllImport("user32.dll")] static extern IntPtr GetForegroundWindow();
    [DllImport("user32.dll", CharSet = CharSet.Unicode)] static extern IntPtr FindWindowW(string className, string windowName);

    class IconSlot {
        public uint Id;
        public string Tip;
        public IntPtr CurrentHandle;
        public Bitmap CurrentBitmap;
        public bool Alt;
    }

    static string logPath;
    static MessageWindow msgWin;
    static MainForm mainForm;
    static FocusForm focusForm;
    static IconSlot[] slots;
    static System.Windows.Forms.Timer pulseTimer;
    static System.Windows.Forms.Timer flashTimer;
    static int toggleCount;

    static void Log(string message) {
        try { File.AppendAllText(logPath, message + "\r\n"); } catch { }
    }

    static Bitmap MakeBitmap(Color fill, Color? center) {
        Bitmap bmp = new Bitmap(32, 32);
        using (Graphics g = Graphics.FromImage(bmp)) {
            g.Clear(fill);
            if (center.HasValue) {
                using (SolidBrush b = new SolidBrush(center.Value)) g.FillRectangle(b, 9, 9, 14, 14);
            }
        }
        return bmp;
    }

    static IconSlot AddIcon(uint id, string tip, Color fill, Color center) {
        IconSlot slot = new IconSlot();
        slot.Id = id;
        slot.Tip = tip;
        slot.CurrentBitmap = MakeBitmap(fill, center);
        slot.CurrentHandle = slot.CurrentBitmap.GetHicon();

        NOTIFYICONDATAW nid = new NOTIFYICONDATAW();
        nid.cbSize = Marshal.SizeOf(typeof(NOTIFYICONDATAW));
        nid.hWnd = msgWin.Handle;
        nid.uID = id;
        nid.uFlags = NIF_MESSAGE | NIF_ICON | NIF_TIP;
        nid.uCallbackMessage = CALLBACK;
        nid.hIcon = slot.CurrentHandle;
        nid.szTip = tip;
        nid.szInfo = "";
        nid.szInfoTitle = "";
        bool add = Shell_NotifyIconW(NIM_ADD, ref nid);
        nid.uVersion = 4;
        bool ver = Shell_NotifyIconW(NIM_SETVERSION, ref nid);
        Log("ICON_ADD id=" + id + " add=" + add + " ver4=" + ver);
        return slot;
    }

    static void ModifyIcon(IconSlot slot, Color fill, Color center) {
        Bitmap oldBmp = slot.CurrentBitmap;
        IntPtr oldHandle = slot.CurrentHandle;
        slot.CurrentBitmap = MakeBitmap(fill, center);
        slot.CurrentHandle = slot.CurrentBitmap.GetHicon();

        NOTIFYICONDATAW nid = new NOTIFYICONDATAW();
        nid.cbSize = Marshal.SizeOf(typeof(NOTIFYICONDATAW));
        nid.hWnd = msgWin.Handle;
        nid.uID = slot.Id;
        nid.uFlags = NIF_ICON;
        nid.uCallbackMessage = CALLBACK;
        nid.hIcon = slot.CurrentHandle;
        nid.szTip = slot.Tip;
        nid.szInfo = "";
        nid.szInfoTitle = "";
        bool ok = Shell_NotifyIconW(NIM_MODIFY, ref nid);
        Log("ICON_MODIFY id=" + slot.Id + " alt=" + (slot.Alt ? 1 : 0) + " ok=" + ok);
        try { oldBmp.Dispose(); } catch { }
    }

    class MessageWindow : NativeWindow {
        protected override void WndProc(ref Message m) {
            if (m.Msg == CALLBACK) {
                long lp = m.LParam.ToInt64();
                int ev = (int)(lp & 0xffff);
                int id = (int)((lp >> 16) & 0xffff);
                string name = "0x" + ev.ToString("X4");
                if (ev == WM_LBUTTONDOWN) name = "WM_LBUTTONDOWN";
                else if (ev == WM_LBUTTONUP) name = "WM_LBUTTONUP";
                else if (ev == WM_LBUTTONDBLCLK) name = "WM_LBUTTONDBLCLK";
                else if (ev == WM_RBUTTONDOWN) name = "WM_RBUTTONDOWN";
                else if (ev == WM_RBUTTONUP) name = "WM_RBUTTONUP";
                else if (ev == WM_CONTEXTMENU) name = "WM_CONTEXTMENU";
                else if (ev == NIN_SELECT) name = "NIN_SELECT";
                Log("CALLBACK " + name + " id=" + id);
                if (ev == NIN_SELECT) {
                    EnsureMainForm();
                    if (!mainForm.Visible) {
                        mainForm.Location = new Point(320, 220);
                        mainForm.Show();
                    }
                    mainForm.Activate();
                    Log("OPEN mainForm visible=" + mainForm.Visible);
                }
            }
            base.WndProc(ref m);
        }
    }

    class MainForm : Form {
        public MainForm() {
            Text = "TrayProbeApp";
            Width = 420; Height = 200;
            StartPosition = FormStartPosition.Manual;
            Location = new Point(320, 220);
            Label label = new Label();
            label.Text = "Tray Interaction Probe App";
            label.Dock = DockStyle.Fill;
            label.TextAlign = ContentAlignment.MiddleCenter;
            Controls.Add(label);
            FormClosing += (s, e) => Log("MAIN_FORM_CLOSING");
        }
    }

    class FocusForm : Form {
        public FocusForm() {
            Text = "TrayProbeFocus";
            Width = 300; Height = 140;
            StartPosition = FormStartPosition.Manual;
            Location = new Point(360, 60);
            Label label = new Label();
            label.Text = "Focus anchor";
            label.Dock = DockStyle.Fill;
            label.TextAlign = ContentAlignment.MiddleCenter;
            Controls.Add(label);
        }
    }

    static void EnsureMainForm() {
        if (mainForm == null || mainForm.IsDisposed) mainForm = new MainForm();
    }

    static void EnsureFocusForm() {
        if (focusForm == null || focusForm.IsDisposed) focusForm = new FocusForm();
    }

    static void StartFlashTest() {
        EnsureMainForm();
        mainForm.Show();
        IntPtr anchor = FindWindowW(null, "TrayFocusAnchor");
        if (anchor != IntPtr.Zero) {
            SetForegroundWindow(anchor);
        }
        Log("FLASH_TEST_START fg=0x" + GetForegroundWindow().ToInt64().ToString("X") + " main=0x" + mainForm.Handle.ToInt64().ToString("X") + " anchor=0x" + anchor.ToInt64().ToString("X"));
        pulseTimer = new System.Windows.Forms.Timer();
        pulseTimer.Interval = 360;
        pulseTimer.Tick += (s, e) => {
            IconSlot slot = slots[0];
            slot.Alt = !slot.Alt;
            toggleCount++;
            if (slot.Alt) ModifyIcon(slot, Color.FromArgb(0, 0, 255), Color.FromArgb(255, 255, 0));
            else ModifyIcon(slot, Color.FromArgb(255, 0, 255), Color.FromArgb(255, 255, 255));
        };
        pulseTimer.Start();
        flashTimer = new System.Windows.Forms.Timer();
        flashTimer.Interval = 1400;
        flashTimer.Tick += (s, e) => {
            if (mainForm == null || mainForm.IsDisposed) return;
            FLASHWINFO info = new FLASHWINFO();
            info.cbSize = (uint)Marshal.SizeOf(typeof(FLASHWINFO));
            info.hwnd = mainForm.Handle;
            info.dwFlags = FLASHW_ALL | FLASHW_TIMERNOFG;
            info.uCount = 4;
            info.dwTimeout = 0;
            bool ok = FlashWindowEx(ref info);
            Log("FLASH_EXEC ok=" + ok + " main=0x" + mainForm.Handle.ToInt64().ToString("X") + " fg=0x" + GetForegroundWindow().ToInt64().ToString("X"));
        };
        flashTimer.Start();
        System.Windows.Forms.Timer once = new System.Windows.Forms.Timer();
        once.Interval = 420;
        once.Tick += (s, e) => {
            once.Stop();
            once.Dispose();
            FLASHWINFO info = new FLASHWINFO();
            info.cbSize = (uint)Marshal.SizeOf(typeof(FLASHWINFO));
            info.hwnd = mainForm.Handle;
            info.dwFlags = FLASHW_ALL | FLASHW_TIMERNOFG;
            info.uCount = 4;
            info.dwTimeout = 0;
            bool ok = FlashWindowEx(ref info);
            Log("FLASH_EXEC_FIRST ok=" + ok);
        };
        once.Start();
    }

    [STAThread]
    static int Main(string[] args) {
        logPath = args.Length > 0 ? args[0] : "tray-interaction-fixture.log";
        int iconCount = 3;
        bool flashTest = false;
        bool showMain = false;
        for (int i = 1; i < args.Length; i++) {
            if (args[i] == "--flash-test") flashTest = true;
            else if (args[i] == "--show") showMain = true;
            else if (args[i].StartsWith("--icons=")) int.TryParse(args[i].Substring(8), out iconCount);
        }
        try { File.WriteAllText(logPath, "FIXTURE_START pid=" + System.Diagnostics.Process.GetCurrentProcess().Id + "\r\n"); } catch { }
        msgWin = new MessageWindow();
        msgWin.CreateHandle(new CreateParams { Caption = "TrayInteractionHidden" });

        int n = Math.Max(1, Math.Min(3, iconCount));
        slots = new IconSlot[n];
        Color[] fills = { Color.FromArgb(255, 0, 255), Color.FromArgb(0, 255, 255), Color.FromArgb(255, 255, 0) };
        Color[] centers = { Color.FromArgb(255, 255, 255), Color.FromArgb(255, 255, 255), Color.FromArgb(0, 0, 0) };
        for (int i = 0; i < n; i++) {
            slots[i] = AddIcon((uint)(100 + i), "WinShell 探针 " + (100 + i), fills[i], centers[i]);
        }
        if (showMain || flashTest) {
            EnsureMainForm();
            mainForm.Show();
        }
        if (flashTest) StartFlashTest();

        ApplicationContext ctx = new ApplicationContext();
        Application.Run(ctx);
        for (int i = 0; i < slots.Length; i++) {
            NOTIFYICONDATAW nid = new NOTIFYICONDATAW();
            nid.cbSize = Marshal.SizeOf(typeof(NOTIFYICONDATAW));
            nid.hWnd = msgWin.Handle;
            nid.uID = slots[i].Id;
            Shell_NotifyIconW(NIM_DELETE, ref nid);
        }
        Log("FIXTURE_EXIT");
        return 0;
    }
}