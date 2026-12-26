using System;
using System.Drawing;
using System.IO;
using System.Runtime.InteropServices;
using System.Windows.Forms;

// Hidden-icon message fixture for the tray overflow hover test.
// Registers a magenta tray icon whose tip is "微信", then sends two
// Shell_NotifyIcon(NIM_MODIFY, NIF_INFO) balloons so the host can show the
// latest message while hovering the icon in the hidden-icons flyout.
static class TrayMessageFixture {
    const int WM_APP = 0x8000;
    const int CALLBACK = WM_APP + 1;
    const uint NIM_ADD = 0;
    const uint NIM_MODIFY = 1;
    const uint NIM_DELETE = 2;
    const uint NIF_MESSAGE = 1;
    const uint NIF_ICON = 2;
    const uint NIF_TIP = 4;
    const uint NIF_INFO = 16;
    const uint ICON_ID = 901;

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

    static string logPath = "tray-message-fixture.log";
    static Form form;
    static IntPtr hIcon = IntPtr.Zero;
    static Timer firstTimer;
    static Timer secondTimer;
    static Timer exitTimer;

    static void Log(string text) {
        try { File.AppendAllText(logPath, text + "\r\n"); } catch { }
    }

    class ProbeForm : Form {
        protected override void WndProc(ref Message m) {
            if (m.Msg == CALLBACK) {
                long lp = m.LParam.ToInt64();
                int ev = (int)(lp & 0xffff);
                Log("CALLBACK 0x" + ev.ToString("X4"));
            }
            base.WndProc(ref m);
        }
    }

    static NOTIFYICONDATAW BaseNid() {
        NOTIFYICONDATAW nid = new NOTIFYICONDATAW();
        nid.cbSize = Marshal.SizeOf(typeof(NOTIFYICONDATAW));
        nid.hWnd = form.Handle;
        nid.uID = ICON_ID;
        nid.szTip = "微信";
        nid.szInfo = "";
        nid.szInfoTitle = "";
        nid.guidItem = Guid.Empty;
        return nid;
    }

    static void SendMessage(string title, string body) {
        NOTIFYICONDATAW info = BaseNid();
        info.uFlags = NIF_INFO;
        info.szInfo = body;
        info.szInfoTitle = title;
        info.dwInfoFlags = 1;
        bool ok = Shell_NotifyIconW(NIM_MODIFY, ref info);
        Log("NIM_MODIFY_INFO title=" + title + " ok=" + ok);
    }

    [STAThread]
    static void Main(string[] args) {
        if (args.Length > 0) logPath = args[0];
        Log("START pid=" + System.Diagnostics.Process.GetCurrentProcess().Id);
        form = new ProbeForm();
        form.Text = "TrayMessageFixture";
        form.ShowInTaskbar = false;
        form.FormBorderStyle = FormBorderStyle.None;
        form.StartPosition = FormStartPosition.Manual;
        form.Location = new Point(-3200, -3200);
        form.Size = new Size(1, 1);

        firstTimer = new Timer { Interval = 1600 };
        secondTimer = new Timer { Interval = 120000 };
        exitTimer = new Timer { Interval = 75000 };

        form.Shown += (s, e) => {
            using (Bitmap bmp = new Bitmap(32, 32)) {
                using (Graphics g = Graphics.FromImage(bmp)) g.Clear(Color.FromArgb(255, 0, 255));
                hIcon = bmp.GetHicon();
            }
            NOTIFYICONDATAW nid = BaseNid();
            nid.uFlags = NIF_MESSAGE | NIF_ICON | NIF_TIP;
            nid.uCallbackMessage = CALLBACK;
            nid.hIcon = hIcon;
            bool add = Shell_NotifyIconW(NIM_ADD, ref nid);
            Log("NIM_ADD=" + add + " hwnd=0x" + form.Handle.ToInt64().ToString("X"));
            firstTimer.Start();
            secondTimer.Start();
            exitTimer.Start();
        };
        firstTimer.Tick += (s, e) => {
            firstTimer.Stop();
            SendMessage("张三", "今晚八点开会，请确认会议材料已上传，并在会前完成批注。");
        };
        secondTimer.Tick += (s, e) => {
            secondTimer.Stop();
            SendMessage("李四", "文件已收到，稍后回复。");
        };
        exitTimer.Tick += (s, e) => {
            exitTimer.Stop();
            form.Close();
        };
        form.FormClosing += (s, e) => {
            NOTIFYICONDATAW nid = BaseNid();
            Shell_NotifyIconW(NIM_DELETE, ref nid);
            Log("NIM_DELETE");
        };
        Application.Run(form);
        Log("EXIT");
    }
}