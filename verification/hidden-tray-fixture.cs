using System;
using System.Drawing;
using System.IO;
using System.Runtime.InteropServices;
using System.Threading;
using System.Windows.Forms;

static class TrayProbe {
    const int WM_APP = 0x8000;
    const int CALLBACK = WM_APP + 1;
    const uint NIM_ADD = 0;
    const uint NIM_SETVERSION = 4;
    const uint NIF_MESSAGE = 1, NIF_ICON = 2, NIF_TIP = 4;
    const int WM_LBUTTONDOWN = 0x0201, WM_LBUTTONUP = 0x0202, WM_LBUTTONDBLCLK = 0x0203;
    const int WM_RBUTTONDOWN = 0x0204, WM_RBUTTONUP = 0x0205, WM_CONTEXTMENU = 0x007B;
    const int NIN_SELECT = 0x0400;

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
    [DllImport("user32.dll")] static extern uint GetDoubleClickTime();

    static string logPath;
    static MessageWindow msgWin;
    static MainForm mainForm;
    static MenuForm menuForm;

    static void Log(string message) {
        File.AppendAllText(logPath, message + "\r\n");
    }

    class MessageWindow : NativeWindow {
        protected override void WndProc(ref Message m) {
            if (m.Msg == CALLBACK) {
                long lp = m.LParam.ToInt64();
                long wp = m.WParam.ToInt64();
                int ev = (int)(lp & 0xffff);
                int id = (int)((lp >> 16) & 0xffff);
                int x = (short)(wp & 0xffff);
                int y = (short)((wp >> 16) & 0xffff);
                string name = "0x" + ev.ToString("X4");
                if (ev == WM_LBUTTONDOWN) name = "WM_LBUTTONDOWN";
                else if (ev == WM_LBUTTONUP) name = "WM_LBUTTONUP";
                else if (ev == WM_LBUTTONDBLCLK) name = "WM_LBUTTONDBLCLK";
                else if (ev == WM_RBUTTONDOWN) name = "WM_RBUTTONDOWN";
                else if (ev == WM_RBUTTONUP) name = "WM_RBUTTONUP";
                else if (ev == WM_CONTEXTMENU) name = "WM_CONTEXTMENU";
                else if (ev == NIN_SELECT) name = "NIN_SELECT";
                Log("CALLBACK " + name + " id=" + id + " x=" + x + " y=" + y);
                if (ev == NIN_SELECT) {
                    if (mainForm == null || mainForm.IsDisposed) mainForm = new MainForm();
                    if (!mainForm.Visible) {
                        mainForm.Location = new Point(320, 220);
                        mainForm.Show();
                    }
                    mainForm.Activate();
                    Log("OPEN mainForm visible=" + mainForm.Visible);
                } else if (ev == WM_CONTEXTMENU) {
                    if (menuForm != null && !menuForm.IsDisposed) menuForm.Close();
                    menuForm = new MenuForm(x, y);
                    menuForm.Show();
                    Log("CONTEXT_MENU_SHOWN visible=" + menuForm.Visible);
                }
                return;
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
            label.Text = "Tray Probe App (single click opened)";
            label.Dock = DockStyle.Fill;
            label.TextAlign = ContentAlignment.MiddleCenter;
            Controls.Add(label);
            FormClosing += (s, e) => Log("MAIN_FORM_CLOSING");
        }
    }

    class MenuForm : Form {
        public MenuForm(int x, int y) {
            Text = "TrayProbeMenu";
            FormBorderStyle = FormBorderStyle.FixedToolWindow;
            ShowInTaskbar = false;
            TopMost = true;
            Width = 200; Height = 110;
            StartPosition = FormStartPosition.Manual;
            int sx = x + 8; int sy = y - 80;
            if (sx < 0) sx = 0; if (sy < 0) sy = 0;
            Location = new Point(sx, sy);
            Button open = new Button();
            open.Text = "打开应用";
            open.Location = new Point(12, 10);
            open.Width = 170; open.Height = 30;
            open.Click += (s, e) => Log("MENU_OPEN_CLICKED");
            Button exit = new Button();
            exit.Text = "退出";
            exit.Location = new Point(12, 46);
            exit.Width = 170; exit.Height = 30;
            exit.Click += (s, e) => {
                Log("EXIT_CLICKED");
                if (mainForm != null && !mainForm.IsDisposed) mainForm.Close();
                Close();
                Application.ExitThread();
            };
            Controls.Add(open);
            Controls.Add(exit);
        }
    }

    [STAThread]
    static int Main(string[] args) {
        logPath = args.Length > 0 ? args[0] : "tray-fixture.log";
        try { File.WriteAllText(logPath, "FIXTURE_START pid=" + System.Diagnostics.Process.GetCurrentProcess().Id + "\r\n"); } catch { }
        msgWin = new MessageWindow();
        msgWin.CreateHandle(new CreateParams { Caption = "TrayProbeHidden" });

        Bitmap bmp = new Bitmap(32, 32);
        using (Graphics g = Graphics.FromImage(bmp)) {
            g.Clear(Color.FromArgb(255, 0, 255));
        }
        IntPtr hIcon = bmp.GetHicon();

        NOTIFYICONDATAW nid = new NOTIFYICONDATAW();
        nid.cbSize = Marshal.SizeOf(typeof(NOTIFYICONDATAW));
        nid.hWnd = msgWin.Handle;
        nid.uID = 100;
        nid.uFlags = NIF_MESSAGE | NIF_ICON | NIF_TIP;
        nid.uCallbackMessage = CALLBACK;
        nid.hIcon = hIcon;
        nid.szTip = "WinShell 托盘探针";
        nid.szInfo = "";
        nid.szInfoTitle = "";
        bool add = Shell_NotifyIconW(NIM_ADD, ref nid);
        nid.uVersion = 4;
        bool ver = Shell_NotifyIconW(NIM_SETVERSION, ref nid);
        Log("NIM_ADD=" + add + " NIM_SETVERSION4=" + ver + " hwnd=0x" + msgWin.Handle.ToInt64().ToString("X") + " dblclick_ms=" + GetDoubleClickTime());

        ApplicationContext ctx = new ApplicationContext();
        Application.Run(ctx);
        Log("FIXTURE_EXIT");
        return 0;
    }
}