"""Foreground-only edit field for the opt-in native keyboard regression."""
import ctypes
import json
import os
import tkinter as tk

ctypes.windll.user32.SetProcessDPIAware()
root = tk.Tk()
root.attributes("-topmost", True)
root.geometry("640x168+%d+%d" % (root.winfo_screenwidth()//2-320, root.winfo_screenheight()//2-84))
root.title("Lazycat Remote keyboard regression")
field = tk.Entry(root, width=40, font=("", 18))
field.pack(expand=True, fill="both", padx=10, pady=10)
root.after(200, field.focus_force)
root.after(60000, root.destroy)
field.bind("<FocusOut>", lambda _: root.destroy())


def owns_focus():
    pid = ctypes.c_ulong()
    user = ctypes.windll.user32
    user.GetWindowThreadProcessId(user.GetForegroundWindow(), ctypes.byref(pid))
    return pid.value == os.getpid() and field.focus_displayof() == field


def clicked(event):
    if owns_focus():
        print(json.dumps({"click": True}), flush=True)


field.bind("<Button-1>", clicked)


def observe():
    # Never arm input until this process owns the keyboard focus.
    if not owns_focus():
        root.after(50, observe)
        return
    print(json.dumps(field.get()), flush=True)
    root.after(50, observe)


root.after(250, observe)
root.mainloop()
