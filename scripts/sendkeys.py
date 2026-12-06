"""Real-input UI test helper: sends key presses to a running Lucis Rover window through its
message loop (WM_KEYDOWN/UP plus a shared keyboard state for Ctrl/Shift), so the full
winit -> keyhook -> egui path is exercised. Works even when the desktop is locked and
SendInput/SendKeys can't reach the window.

Usage: python scripts/sendkeys.py <pid> down ctrl+c ctrl+v shift+del ctrl+z
Keys: down ctrl shift del c v x z ins (combine with +).
"""import ctypes, sys, time
from ctypes import wintypes
u=ctypes.windll.user32; k=ctypes.windll.kernel32
pid=int(sys.argv[1]); seq=sys.argv[2:]
hw=[]
@ctypes.WINFUNCTYPE(wintypes.BOOL, wintypes.HWND, wintypes.LPARAM)
def cb(h,l):
    p=wintypes.DWORD(); u.GetWindowThreadProcessId(h,ctypes.byref(p))
    if p.value==pid and u.IsWindowVisible(h): hw.append(h)
    return True
u.EnumWindows(cb,0)
h=hw[0]
tid=u.GetWindowThreadProcessId(h,None)
print('attach', u.AttachThreadInput(k.GetCurrentThreadId(),tid,True))
VK={'down':0x28,'ctrl':0x11,'shift':0x10,'del':0x2E,'c':0x43,'v':0x56,'x':0x58,'z':0x5A,'ins':0x2D}
SC={0x28:0x150,0x2E:0x153,0x43:0x2E,0x56:0x2F,0x58:0x2D,0x5A:0x2C,0x2D:0x152}
for step in seq:
    keys=[VK[x] for x in step.split('+')]
    mods=[x for x in keys if x in (0x11,0x10)]; key=[x for x in keys if x not in (0x11,0x10)][0]
    st=(ctypes.c_ubyte*256)(); u.GetKeyboardState(st)
    for m in mods:
        st[m]=0x80; st[{0x11:0xA2,0x10:0xA0}[m]]=0x80
    u.SetKeyboardState(st)
    sc=SC[key]; lp=1|((sc&0xff)<<16)|((1 if sc&0x100 else 0)<<24)
    u.SendMessageW(h,0x100,key,lp)
    time.sleep(0.05)
    u.SendMessageW(h,0x101,key,lp|(3<<30))
    for m in mods:
        st[m]=0; st[{0x11:0xA2,0x10:0xA0}[m]]=0
    u.SetKeyboardState(st)
    time.sleep(0.7)
