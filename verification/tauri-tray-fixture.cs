using System;
using System.Drawing;
using System.IO;
using System.Runtime.InteropServices;
using System.Windows.Forms;

// Mimics the Windows tray path used by Tauri 2 / tray-icon 0.25:
// - legacy NOTIFYICONDATA registration (no NIF_GUID, no NIM_SETVERSION)
// - every tray callback first calls Shell_NotifyIconGetRect and drops the event
//   when it fails
// - left click (WM_LBUTTONUP) opens the main window
// - right click (WM_RBUTTONUP) opens a popup menu anchored at the tray rect
static class TauriTrayProbe {
    const int WM_APP = 0x8000;
    const int CALLBACK = WM_APP + 7;
    const uint NIM_ADD = 0, NIM_DELETE = 2;
    const uint NIF_MESSAGE = 1, NIF_ICON = 2, NIF_TIP = 4;
    const int WM_LBUTTONDOWN = 0x0201, WM_LBUTTONUP = 0x0202;
    const int WM_RBUTTONDOWN = 0x0204, WM_RBUTTONUP = 0x0205;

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
    struct RECT { public int left, top, right, bottom; }
    [StructLayout(LayoutKind.Sequential)]
    struct NOTIFYICONIDENTIFIER {
        public int cbSize;
        public IntPtr hWnd;
        public uint uID;
        public Guid guidItem;
    }
    [DllImport("shell32.dll", CharSet = CharSet.Unicode)]
    static extern bool Shell_NotifyIconW(uint message, ref NOTIFYICONDATAW data);
    [DllImport("shell32.dll")]
    static extern int Shell_NotifyIconGetRect(ref NOTIFYICONIDENTIFIER id, out RECT rect);

    static string logPath;
    static MessageWindow msgWin;
    static MainForm mainForm;
    static MenuForm menuForm;
    static uint iconId = 0;

    static void Log(string message) {
        File.AppendAllText(logPath, message + "\r\n");
    }

    class MessageWindow : NativeWindow {
        protected override void WndProc(ref Message m) {
            if (m.Msg == CALLBACK) {
                int raw = (int)(m.LParam.ToInt64() & 0xffff);
                var id = new NOTIFYICONIDENTIFIER {
                    cbSize = Marshal.SizeOf(typeof(NOTIFYICONIDENTIFIER)),
                    hWnd = Handle,
                    uID = iconId,
                    guidItem = Guid.Empty,
                };
                RECT rect;
                int hr = Shell_NotifyIconGetRect(ref id, out rect);
                if (hr != 0) {
                    Log("GETRECT_FAIL raw=0x" + raw.ToString("X4") + " hr=0x" + hr.ToString("X8"));
                    return;
                }
                Log("CALLBACK raw=0x" + raw.ToString("X4") + " rect=" + rect.left + "," + rect.top + "," + rect.right + "," + rect.bottom);
                if (raw == WM_LBUTTONUP) {
                    if (mainForm == null || mainForm.IsDisposed) mainForm = new MainForm();
                    if (!mainForm.Visible) mainForm.Show();
                    mainForm.Activate();
                    Log("OPEN visible=" + mainForm.Visible + " text=" + mainForm.Text);
                } else if (raw == WM_RBUTTONUP) {
                    if (menuForm != null && !menuForm.IsDisposed) menuForm.Close();
                    menuForm = new MenuForm(rect.left, rect.bottom);
                    menuForm.Show();
                    Log("MENU_SHOWN visible=" + menuForm.Visible + " at=" + menuForm.Left + "," + menuForm.Top);
                }
                return;
            }
            base.WndProc(ref m);
        }
    }

    class MainForm : Form {
        public MainForm() {
            Text = "TauriTrayProbeApp";
            Width = 360; Height = 160;
            StartPosition = FormStartPosition.Manual;
            Location = new Point(260, 180);
        }
    }

    class MenuForm : Form {
        public MenuForm(int x, int bottom) {
            Text = "TauriTrayProbeMenu";
            FormBorderStyle = FormBorderStyle.FixedToolWindow;
            ShowInTaskbar = false;
            TopMost = true;
            Width = 190; Height = 120;
            StartPosition = FormStartPosition.Manual;
            int sx = Math.Max(0, x);
            int sy = Math.Max(0, bottom - Height);
            Location = new Point(sx, sy);
            Controls.Add(new Button { Text = "Open", Location = new Point(12, 10), Width = 160, Height = 30 });
        }
    }

    [STAThread]
    static int Main(string[] args) {
        logPath = args.Length > 0 ? args[0] : "tauri-tray-fixture.log";
        iconId = args.Length > 1 ? uint.Parse(args[1]) : 42u;
        File.WriteAllText(logPath, "FIXTURE_START pid=" + System.Diagnostics.Process.GetCurrentProcess().Id + "\r\n");
        msgWin = new MessageWindow();
        msgWin.CreateHandle(new CreateParams { Caption = "TauriTrayProbeHidden" });
        Bitmap bmp = new Bitmap(32, 32);
        using (Graphics g = Graphics.FromImage(bmp)) g.Clear(Color.FromArgb(0, 190, 255));
        IntPtr hIcon = bmp.GetHicon();
        NOTIFYICONDATAW nid = new NOTIFYICONDATAW();
        nid.cbSize = Marshal.SizeOf(typeof(NOTIFYICONDATAW));
        nid.hWnd = msgWin.Handle;
        nid.uID = iconId;
        nid.uFlags = NIF_MESSAGE | NIF_ICON | NIF_TIP;
        nid.uCallbackMessage = CALLBACK;
        nid.hIcon = hIcon;
        nid.szTip = "Tauri 托盘探针";
        nid.szInfo = "";
        nid.szInfoTitle = "";
        // Deliberately legacy v0 registration like tray-icon 0.25.
        bool add = Shell_NotifyIconW(NIM_ADD, ref nid);
        Log("NIM_ADD=" + add + " hwnd=0x" + msgWin.Handle.ToInt64().ToString("X") + " id=" + iconId);
        Application.ApplicationExit += delegate {
            try { Shell_NotifyIconW(NIM_DELETE, ref nid); } catch { }
        };
        Application.Run(new ApplicationContext());
        return 0;
    }
}