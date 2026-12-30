#!/usr/bin/env python3
"""Check stock Mesa EGL and the NVIDIA userspace libraries without a GPU."""
import ctypes
import json
import os
from pathlib import Path
import sys


def check_nvidia():
    dispatch = Path("/usr/lib/uflinux-nvidia")
    for pattern in ("libEGL_mesa.so*", "libGLX_mesa.so*", "libgallium*.so*", "libgbm.so*"):
        matches = sorted(dispatch.glob(pattern))
        if matches:
            raise SystemExit(f"NVIDIA package contains a private Mesa library: {matches[0]}")

    config = Path("/usr/share/glvnd/egl_vendor.d/10_nvidia.json")
    os.environ["__EGL_VENDOR_LIBRARY_FILENAMES"] = str(config)
    egl = ctypes.CDLL(str(dispatch / "libEGL.so.1"))
    vendor = ctypes.CDLL(json.loads(config.read_text())["ICD"]["library_path"])
    getattr(vendor, "__egl_Main")
    EGL_EXTENSIONS = 0x3055
    egl.eglQueryString.argtypes = [ctypes.c_void_p, ctypes.c_int]
    egl.eglQueryString.restype = ctypes.c_char_p
    if not egl.eglQueryString(None, EGL_EXTENSIONS):
        raise SystemExit("NVIDIA EGL dispatch could not query client extensions")
    print("NVIDIA EGL dispatcher and vendor loaded")


def check_mesa():
    os.environ["LIBGL_ALWAYS_SOFTWARE"] = "1"
    egl = ctypes.CDLL("/usr/lib/libEGL.so.1")
    egl.eglGetPlatformDisplay.argtypes = [ctypes.c_uint, ctypes.c_void_p, ctypes.c_void_p]
    egl.eglGetPlatformDisplay.restype = ctypes.c_void_p
    egl.eglInitialize.argtypes = [ctypes.c_void_p, ctypes.c_void_p, ctypes.c_void_p]
    egl.eglInitialize.restype = ctypes.c_uint
    egl.eglTerminate.argtypes = [ctypes.c_void_p]
    egl.eglTerminate.restype = ctypes.c_uint
    egl.eglGetError.restype = ctypes.c_uint

    EGL_PLATFORM_SURFACELESS_MESA = 0x31DD
    display = egl.eglGetPlatformDisplay(EGL_PLATFORM_SURFACELESS_MESA, None, None)
    if not display or not egl.eglInitialize(display, None, None):
        raise SystemExit(f"Stock Mesa EGL initialization failed (EGL error 0x{egl.eglGetError():x})")
    egl.eglTerminate(display)
    print("Stock Mesa EGL initialized with software rendering")


def check_vaapi():
    path = Path("/usr/lib/dri/nvidia_drv_video.so")
    if path.is_symlink() or not path.is_file():
        raise SystemExit(f"Missing native NVIDIA VA-API driver at {path}")
    getattr(ctypes.CDLL("libcuda.so.1"), "cuInit")
    getattr(ctypes.CDLL("libnvcuvid.so.1"), "cuvidCreateDecoder")
    getattr(ctypes.CDLL("libva.so.2"), "vaInitialize")
    getattr(ctypes.CDLL(str(path)), "__vaDriverInit_1_0")
    print("NVIDIA VA-API driver and its CUDA and NVDEC libraries loaded")


if __name__ == "__main__":
    {"mesa": check_mesa, "nvidia": check_nvidia, "vaapi": check_vaapi}[sys.argv[1]]()
