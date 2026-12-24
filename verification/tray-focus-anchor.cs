using System;
using System.Runtime.InteropServices;
using System.Windows.Forms;

static class TrayFocusAnchor {
    [DllImport("user32.dll")] static extern bool SetForegroundWindow(IntPtr hWnd);
    [STAThread]
    static void Main() {
        Form form = new Form();
        form.Text = "TrayFocusAnchor";
        form.Width = 240; form.Height = 120;
        form.StartPosition = FormStartPosition.Manual;
        form.Location = new System.Drawing.Point(700, 180);
        form.ShowInTaskbar = false;
        form.Shown += (s, e) => {
            form.Activate();
            SetForegroundWindow(form.Handle);
        };
        Application.Run(form);
    }
}