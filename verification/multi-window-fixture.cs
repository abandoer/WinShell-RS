using System;
using System.Drawing;
using System.Windows.Forms;

namespace MultiWindowFixture {
    static class Program {
        [STAThread]
        static void Main(string[] args) {
            int count = 3;
            string prefix = "WinShell Test Window";
            if (args.Length >= 1 && !int.TryParse(args[0], out count)) count = 3;
            if (count < 1) count = 1;
            if (args.Length >= 2) prefix = args[1];
            Application.EnableVisualStyles();
            var forms = new Form[count];
            for (int i = 0; i < count; i++) {
                var form = new Form();
                form.Text = prefix + " " + (i + 1);
                form.StartPosition = FormStartPosition.Manual;
                form.Location = new Point(80 + (i % 5) * 36, 80 + (i / 5) * 36);
                form.Size = new Size(520, 320);
                form.BackColor = Color.FromArgb(24 + (i * 17) % 120, 64, 120);
                form.ShowInTaskbar = true;
                forms[i] = form;
            }
            var timer = new Timer();
            timer.Interval = 60000;
            timer.Tick += delegate { if (forms.Length > 0 && !forms[0].Visible) Application.Exit(); };
            for (int i = 0; i < count; i++) forms[i].Show();
            timer.Start();
            Application.Run(forms[0]);
        }
    }
}