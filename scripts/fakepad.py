"""用 uinput 造一个虚拟手柄，分三段发事件，测试 zaigan 的手柄检测。"""
import fcntl, os, struct, sys, time

UI_SET_EVBIT, UI_SET_KEYBIT, UI_SET_ABSBIT = 0x40045564, 0x40045565, 0x40045567
UI_DEV_CREATE, UI_DEV_DESTROY = 0x5501, 0x5502
EV_SYN, EV_KEY, EV_ABS = 0, 1, 3
BTN_SOUTH, BTN_EAST, BTN_START = 0x130, 0x131, 0x13B
ABS_X, ABS_Y = 0, 1

fd = os.open("/dev/uinput", os.O_WRONLY | os.O_NONBLOCK)
fcntl.ioctl(fd, UI_SET_EVBIT, EV_KEY)
fcntl.ioctl(fd, UI_SET_EVBIT, EV_ABS)
for b in (BTN_SOUTH, BTN_EAST, BTN_START):
    fcntl.ioctl(fd, UI_SET_KEYBIT, b)
for a in (ABS_X, ABS_Y):
    fcntl.ioctl(fd, UI_SET_ABSBIT, a)

absmax = [0] * 64; absmin = [0] * 64
for a in (ABS_X, ABS_Y):
    absmin[a], absmax[a] = -32768, 32767
dev = struct.pack("80sHHHHi", b"zaigan test pad", 3, 0x1234, 0x5678, 1, 0)
dev += struct.pack("64i", *absmax) + struct.pack("64i", *absmin) + struct.pack("64i", *[0] * 64) + struct.pack("64i", *[0] * 64)
os.write(fd, dev)
fcntl.ioctl(fd, UI_DEV_CREATE)

def emit(t, c, v):
    os.write(fd, struct.pack("llHHi", 0, 0, t, c, v))
    os.write(fd, struct.pack("llHHi", 0, 0, EV_SYN, 0, 0))

def log(msg):
    print(f"[{time.strftime('%H:%M:%S')}] {msg}", flush=True)

try:
    time.sleep(8)  # 等 udev 打标签、zaigan 每 5 秒扫一次
    log("阶段 1：摇杆漂移 ±300（不应算活动）")
    for i in range(80):
        emit(EV_ABS, ABS_X, 300 if i % 2 else -300)
        time.sleep(0.1)
    time.sleep(3)
    log("阶段 2：摇杆大幅推动（应算活动）")
    for v in (0, 16000, 32000, 0):
        emit(EV_ABS, ABS_X, v)
        time.sleep(0.2)
    time.sleep(6)
    log("阶段 3：按 A 键（应算活动）")
    emit(EV_KEY, BTN_SOUTH, 1); time.sleep(0.1); emit(EV_KEY, BTN_SOUTH, 0)
    time.sleep(3)
finally:
    fcntl.ioctl(fd, UI_DEV_DESTROY)
    os.close(fd)
    log("虚拟手柄已移除")
