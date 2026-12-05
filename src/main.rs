#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

use serde::{Deserialize, Serialize};
use std::{
    fs,
    mem::{size_of, zeroed},
    path::{Path, PathBuf},
    ptr::{null, null_mut},
};
use windows_sys::Win32::{
    Foundation::{ERROR_FILE_NOT_FOUND, ERROR_PATH_NOT_FOUND, HWND, LPARAM, POINT, RECT, WPARAM},
    Graphics::{
        Gdi::{
            BeginPaint, BitBlt, CreateCompatibleBitmap, CreateCompatibleDC, DeleteDC, DeleteObject,
            EndPaint, InvalidateRect, SelectObject, UpdateWindow, HBITMAP, HDC, HGDIOBJ,
            PAINTSTRUCT, SRCCOPY,
        },
        GdiPlus::{
            FrameDimensionTime, GdipCreateFromHDC, GdipDeleteGraphics, GdipDisposeImage,
            GdipDrawImageRectI, GdipGetPropertyItem, GdipGetPropertyItemSize, GdipGraphicsClear,
            GdipImageGetFrameCount, GdipImageSelectActiveFrame, GdipLoadImageFromFile,
            GdiplusShutdown, GdiplusStartup, GdiplusStartupInput, GpGraphics, GpImage,
            PropertyItem, PropertyTagFrameDelay,
        },
    },
    System::{
        LibraryLoader::GetModuleHandleW,
        Registry::{
            RegCloseKey, RegCreateKeyW, RegDeleteValueW, RegOpenKeyExW, RegSetValueExW,
            HKEY_CURRENT_USER, KEY_SET_VALUE, REG_SZ,
        },
    },
    UI::{
        Controls::Dialogs::{
            CommDlgExtendedError, GetOpenFileNameW, OFN_ALLOWMULTISELECT, OFN_EXPLORER,
            OFN_FILEMUSTEXIST, OFN_PATHMUSTEXIST, OPENFILENAMEW,
        },
        Controls::BST_CHECKED,
        Shell::{
            Shell_NotifyIconW, NIF_ICON, NIF_MESSAGE, NIF_TIP, NIM_ADD, NIM_DELETE, NOTIFYICONDATAW,
        },
        WindowsAndMessaging::{
            AppendMenuW, CreatePopupMenu, CreateWindowExW, DefWindowProcW, DestroyMenu,
            DestroyWindow, DispatchMessageW, EnumWindows, FindWindowExW, FindWindowW,
            GetClientRect, GetCursorPos, GetMessageW, GetSystemMetrics, GetWindow, GetWindowTextW,
            KillTimer, LoadCursorW, LoadIconW, MessageBoxW, PostQuitMessage, RegisterClassW,
            SendMessageTimeoutW, SendMessageW, SetForegroundWindow, SetTimer, SetWindowTextW,
            ShowWindow, TrackPopupMenu, TranslateMessage, BM_GETCHECK, BM_SETCHECK,
            BS_AUTOCHECKBOX, ES_NUMBER, GW_HWNDNEXT, IDC_ARROW, IDI_APPLICATION, LBS_NOTIFY,
            LB_ADDSTRING, LB_GETCURSEL, LB_RESETCONTENT, LB_SETCURSEL, MB_ICONERROR, MB_OK,
            MF_STRING, SM_CXSCREEN, SM_CYSCREEN, SW_HIDE, SW_SHOW, TPM_RETURNCMD, TPM_RIGHTBUTTON,
            WM_APP, WM_CLOSE, WM_COMMAND, WM_CREATE, WM_DESTROY, WM_ERASEBKGND, WM_LBUTTONUP,
            WM_PAINT, WM_RBUTTONUP, WM_TIMER, WNDCLASSW, WS_BORDER, WS_CHILD, WS_MAXIMIZEBOX,
            WS_OVERLAPPEDWINDOW, WS_TABSTOP, WS_THICKFRAME, WS_VISIBLE,
        },
    },
};

const APP_NAME: &str = "GIF Desktop";
const CLASS_MAIN: &str = "GifDesktopMainWindow";
const CLASS_WALLPAPER: &str = "GifDesktopWallpaper";
const TRAY_MESSAGE: u32 = WM_APP + 1;
const FRAME_TIMER: usize = 1;
const PLAYLIST_TIMER: usize = 2;
const ID_ADD: usize = 1001;
const ID_REMOVE: usize = 1002;
const ID_START: usize = 1003;
const ID_LIST: usize = 1004;
const ID_INTERVAL: usize = 1005;
const ID_ROTATE: usize = 1006;
const ID_STARTUP: usize = 1007;
const MENU_SETTINGS: usize = 2001;
const MENU_PAUSE: usize = 2002;
const MENU_EXIT: usize = 2003;

#[derive(Clone, Serialize, Deserialize)]
struct Settings {
    gifs: Vec<String>,
    interval_seconds: u32,
    #[serde(default)]
    rotate_playlist: bool,
    #[serde(default)]
    selected_gif: Option<String>,
    #[serde(default = "startup_enabled_by_default")]
    start_with_windows: bool,
}

fn startup_enabled_by_default() -> bool {
    true
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            gifs: Vec::new(),
            interval_seconds: 30,
            rotate_playlist: false,
            selected_gif: None,
            start_with_windows: startup_enabled_by_default(),
        }
    }
}

struct App {
    settings: Settings,
    main_window: HWND,
    list_box: HWND,
    interval_edit: HWND,
    rotate_checkbox: HWND,
    startup_checkbox: HWND,
    wallpaper: HWND,
    tray: NOTIFYICONDATAW,
    tray_active: bool,
    gdiplus_token: usize,
    image: *mut GpImage,
    frame_count: u32,
    frame_index: u32,
    frame_delays: Vec<u32>,
    gif_index: usize,
    back_buffer_dc: HDC,
    back_buffer_bitmap: HBITMAP,
    back_buffer_previous: HGDIOBJ,
    back_buffer_width: i32,
    back_buffer_height: i32,
    back_buffer_error_shown: bool,
    paused: bool,
}

static mut APP: *mut App = null_mut();
static mut WORKER_WINDOW: HWND = null_mut();

fn wide(text: &str) -> Vec<u16> {
    text.encode_utf16().chain(std::iter::once(0)).collect()
}

fn icon_resource_id() -> *const u16 {
    std::ptr::without_provenance(1)
}

fn settings_path() -> Result<PathBuf, String> {
    let appdata = std::env::var_os("APPDATA")
        .map(PathBuf::from)
        .ok_or_else(|| "No se encontró la carpeta de datos de usuario de Windows.".to_string())?;
    Ok(appdata.join("GifDesktop").join("settings.json"))
}

fn load_settings() -> Result<Settings, String> {
    let path = settings_path()?;
    if !path.exists() {
        return Ok(Settings::default());
    }
    let bytes = fs::read(&path).map_err(|e| format!("No se pudo leer la configuración: {e}"))?;
    serde_json::from_slice(&bytes).map_err(|e| format!("Configuración inválida: {e}"))
}

fn save_settings(settings: &Settings) -> Result<(), String> {
    let path = settings_path()?;
    let folder = path
        .parent()
        .ok_or_else(|| "No se pudo determinar la carpeta de configuración.".to_string())?;
    fs::create_dir_all(folder).map_err(|e| format!("No se pudo crear la configuración: {e}"))?;
    let bytes =
        serde_json::to_vec_pretty(settings).map_err(|e| format!("Error de configuración: {e}"))?;
    fs::write(path, bytes).map_err(|e| format!("No se pudo guardar la configuración: {e}"))
}

fn sync_startup(enabled: bool) -> Result<(), String> {
    let subkey = wide(r"Software\Microsoft\Windows\CurrentVersion\Run");
    let value_name = wide("GifDesktop");
    let command_line = if enabled {
        let exe = std::env::current_exe()
            .map_err(|e| format!("No se pudo localizar el ejecutable: {e}"))?;
        let mut command = vec![b'"' as u16];
        use std::os::windows::ffi::OsStrExt;
        command.extend(exe.as_os_str().encode_wide());
        command.push(b'"' as u16);
        command.push(0);
        Some(command)
    } else {
        None
    };

    unsafe {
        let mut key = null_mut();
        let open_status = if enabled {
            RegCreateKeyW(HKEY_CURRENT_USER, subkey.as_ptr(), &mut key)
        } else {
            let status = RegOpenKeyExW(
                HKEY_CURRENT_USER,
                subkey.as_ptr(),
                0,
                KEY_SET_VALUE,
                &mut key,
            );
            if status == ERROR_FILE_NOT_FOUND || status == ERROR_PATH_NOT_FOUND {
                return Ok(());
            }
            status
        };
        if open_status != 0 {
            return Err(format!(
                "No se pudo abrir la configuración de inicio de Windows (error {open_status})."
            ));
        }

        let status = if let Some(command) = command_line {
            RegSetValueExW(
                key,
                value_name.as_ptr(),
                0,
                REG_SZ,
                command.as_ptr() as *const u8,
                (command.len() * size_of::<u16>()) as u32,
            )
        } else {
            let status = RegDeleteValueW(key, value_name.as_ptr());
            if status == ERROR_FILE_NOT_FOUND {
                0
            } else {
                status
            }
        };
        let close_status = RegCloseKey(key);
        if status != 0 {
            return Err(format!(
                "No se pudo actualizar el inicio de Windows (error {status})."
            ));
        }
        if close_status != 0 {
            return Err(format!(
                "No se pudo cerrar la configuración de inicio de Windows (error {close_status})."
            ));
        }
    }
    Ok(())
}

unsafe fn show_error(owner: HWND, message: &str) {
    let text = wide(message);
    let caption = wide(APP_NAME);
    MessageBoxW(owner, text.as_ptr(), caption.as_ptr(), MB_OK | MB_ICONERROR);
}

unsafe fn create_control(
    parent: HWND,
    class_name: &str,
    label: &str,
    style: u32,
    bounds: (i32, i32, i32, i32),
    id: usize,
) -> HWND {
    let class_name = wide(class_name);
    let label = wide(label);
    CreateWindowExW(
        0,
        class_name.as_ptr(),
        label.as_ptr(),
        style,
        bounds.0,
        bounds.1,
        bounds.2,
        bounds.3,
        parent,
        id as _,
        GetModuleHandleW(null()),
        null(),
    )
}

unsafe fn refresh_list(app: &mut App) {
    SendMessageW(app.list_box, LB_RESETCONTENT, 0, 0);
    for path in &app.settings.gifs {
        let label = Path::new(path)
            .file_name()
            .map(|name| name.to_string_lossy().into_owned())
            .unwrap_or_else(|| path.clone());
        let label = wide(&label);
        SendMessageW(app.list_box, LB_ADDSTRING, 0, label.as_ptr() as LPARAM);
    }
    if let Some(selected) = app
        .settings
        .selected_gif
        .as_ref()
        .and_then(|path| app.settings.gifs.iter().position(|gif| gif == path))
        .or_else(|| (!app.settings.gifs.is_empty()).then_some(0))
    {
        app.settings.selected_gif = Some(app.settings.gifs[selected].clone());
        SendMessageW(app.list_box, LB_SETCURSEL, selected, 0);
    } else {
        app.settings.selected_gif = None;
    }
}

unsafe fn sync_selected_gif(app: &mut App) {
    let selected = SendMessageW(app.list_box, LB_GETCURSEL, 0, 0);
    if selected >= 0 && (selected as usize) < app.settings.gifs.len() {
        app.settings.selected_gif = Some(app.settings.gifs[selected as usize].clone());
    }
}

unsafe fn add_tray_icon(app: &mut App) -> Result<(), String> {
    let mut tray: NOTIFYICONDATAW = zeroed();
    tray.cbSize = size_of::<NOTIFYICONDATAW>() as u32;
    tray.hWnd = app.main_window;
    tray.uID = 1;
    tray.uFlags = NIF_ICON | NIF_MESSAGE | NIF_TIP;
    tray.uCallbackMessage = TRAY_MESSAGE;
    tray.hIcon = LoadIconW(GetModuleHandleW(null()), icon_resource_id());
    if tray.hIcon.is_null() {
        return Err("No se pudo cargar el icono de la aplicación.".to_string());
    }
    let tip = wide(APP_NAME);
    tray.szTip[..tip.len()].copy_from_slice(&tip);
    if Shell_NotifyIconW(NIM_ADD, &tray) == 0 {
        return Err("Windows no pudo crear el icono del área de notificación.".to_string());
    }
    app.tray = tray;
    app.tray_active = true;
    Ok(())
}

unsafe extern "system" fn find_worker(window: HWND, _: LPARAM) -> i32 {
    let class_name = wide("SHELLDLL_DefView");
    let desktop_view = FindWindowExW(window, null_mut(), class_name.as_ptr(), null());
    if !desktop_view.is_null() {
        WORKER_WINDOW = GetWindow(window, GW_HWNDNEXT);
        return 0;
    }
    1
}

unsafe fn ensure_wallpaper(app: &mut App) -> Result<(), String> {
    if !app.wallpaper.is_null() {
        return Ok(());
    }

    let progman_name = wide("Progman");
    let progman = FindWindowW(progman_name.as_ptr(), null());
    if !progman.is_null() {
        let mut result = 0usize;
        SendMessageTimeoutW(progman, 0x052C, 0xD, 0, 0, 1000, &mut result);
    }
    WORKER_WINDOW = null_mut();
    EnumWindows(Some(find_worker), 0);
    let parent = if WORKER_WINDOW.is_null() {
        progman
    } else {
        WORKER_WINDOW
    };
    if parent.is_null() {
        return Err("No se encontró el escritorio de Windows.".to_string());
    }
    let class_name = wide(CLASS_WALLPAPER);
    let width = GetSystemMetrics(SM_CXSCREEN).max(1);
    let height = GetSystemMetrics(SM_CYSCREEN).max(1);
    app.wallpaper = CreateWindowExW(
        0,
        class_name.as_ptr(),
        wide(APP_NAME).as_ptr(),
        WS_CHILD | WS_VISIBLE,
        0,
        0,
        width,
        height,
        parent,
        null_mut(),
        GetModuleHandleW(null()),
        null(),
    );
    if app.wallpaper.is_null() {
        return Err("No se pudo crear la ventana de fondo.".to_string());
    }
    Ok(())
}

unsafe fn release_back_buffer(app: &mut App) {
    if !app.back_buffer_dc.is_null() {
        if !app.back_buffer_previous.is_null() {
            SelectObject(app.back_buffer_dc, app.back_buffer_previous);
        }
        if !app.back_buffer_bitmap.is_null() {
            DeleteObject(app.back_buffer_bitmap);
        }
        DeleteDC(app.back_buffer_dc);
    }
    app.back_buffer_dc = null_mut();
    app.back_buffer_bitmap = null_mut();
    app.back_buffer_previous = null_mut();
    app.back_buffer_width = 0;
    app.back_buffer_height = 0;
}

unsafe fn ensure_back_buffer(app: &mut App, target: HDC, width: i32, height: i32) -> bool {
    if !app.back_buffer_dc.is_null()
        && app.back_buffer_width == width
        && app.back_buffer_height == height
    {
        return true;
    }
    release_back_buffer(app);
    if width <= 0 || height <= 0 {
        return false;
    }
    let dc = CreateCompatibleDC(target);
    if dc.is_null() {
        return false;
    }
    let bitmap = CreateCompatibleBitmap(target, width, height);
    if bitmap.is_null() {
        DeleteDC(dc);
        return false;
    }
    let previous = SelectObject(dc, bitmap);
    if previous.is_null() || previous as isize == -1 {
        DeleteObject(bitmap);
        DeleteDC(dc);
        return false;
    }
    app.back_buffer_dc = dc;
    app.back_buffer_bitmap = bitmap;
    app.back_buffer_previous = previous;
    app.back_buffer_width = width;
    app.back_buffer_height = height;
    true
}

unsafe fn frame_delay_from_gif(image: *mut GpImage, count: u32) -> Vec<u32> {
    let mut delays = vec![100; count.max(1) as usize];
    let mut property_size = 0u32;
    if GdipGetPropertyItemSize(image, PropertyTagFrameDelay, &mut property_size) != 0
        || property_size < size_of::<PropertyItem>() as u32
    {
        return delays;
    }
    let mut bytes = vec![0u8; property_size as usize];
    let item = bytes.as_mut_ptr() as *mut PropertyItem;
    if GdipGetPropertyItem(image, PropertyTagFrameDelay, property_size, item) != 0
        || (*item).value.is_null()
    {
        return delays;
    }
    let available = ((*item).length as usize / size_of::<u32>()).min(delays.len());
    let values = std::slice::from_raw_parts((*item).value as *const u32, available);
    for (index, centiseconds) in values.iter().enumerate() {
        delays[index] = if *centiseconds == 0 {
            100
        } else {
            (centiseconds.saturating_mul(10)).clamp(20, 60_000)
        };
    }
    delays
}

unsafe fn render_wallpaper(app: &App, target: HDC, width: i32, height: i32) -> bool {
    let mut graphics: *mut GpGraphics = null_mut();
    if GdipCreateFromHDC(target, &mut graphics) != 0 || graphics.is_null() {
        return false;
    }
    let mut success = GdipGraphicsClear(graphics, 0xFF00_0000) == 0;
    if success && !app.image.is_null() {
        success = GdipDrawImageRectI(graphics, app.image, 0, 0, width, height) == 0;
    }
    GdipDeleteGraphics(graphics);
    success
}

unsafe fn open_gif(app: &mut App, index: usize) -> Result<(), String> {
    if index >= app.settings.gifs.len() {
        return Err("No hay GIF seleccionado.".to_string());
    }
    let path = PathBuf::from(&app.settings.gifs[index]);
    let path_wide: Vec<u16> = {
        use std::os::windows::ffi::OsStrExt;
        path.as_os_str().encode_wide().chain(Some(0)).collect()
    };
    let mut image = null_mut();
    if GdipLoadImageFromFile(path_wide.as_ptr(), &mut image) != 0 || image.is_null() {
        app.gif_index = index;
        return Err(format!("No se pudo abrir el GIF:\n{}", path.display()));
    }
    let mut frame_count = 1u32;
    if GdipImageGetFrameCount(image, &FrameDimensionTime, &mut frame_count) != 0 {
        frame_count = 1;
    }
    frame_count = frame_count.max(1);
    let delays = frame_delay_from_gif(image, frame_count);
    if !app.image.is_null() {
        GdipDisposeImage(app.image);
    }
    app.image = image;
    app.frame_count = frame_count;
    app.frame_delays = delays;
    app.frame_index = 0;
    app.gif_index = index;
    GdipImageSelectActiveFrame(app.image, &FrameDimensionTime, 0);
    if !app.wallpaper.is_null() {
        if app.frame_count > 1 {
            SetTimer(app.wallpaper, FRAME_TIMER, app.frame_delays[0], None);
        } else {
            KillTimer(app.wallpaper, FRAME_TIMER);
        }
        InvalidateRect(app.wallpaper, null(), 0);
    }
    Ok(())
}

unsafe fn start_playback(app: &mut App) -> Result<(), String> {
    if app.settings.gifs.is_empty() {
        return Err("Agrega al menos un archivo GIF.".to_string());
    }
    ensure_wallpaper(app)?;
    open_gif(app, selected_gif_index(&app.settings))?;
    if app.settings.rotate_playlist && app.settings.gifs.len() > 1 {
        SetTimer(
            app.wallpaper,
            PLAYLIST_TIMER,
            app.settings.interval_seconds.saturating_mul(1000).max(1000),
            None,
        );
    } else {
        KillTimer(app.wallpaper, PLAYLIST_TIMER);
    }
    app.paused = false;
    ShowWindow(app.wallpaper, SW_SHOW);
    Ok(())
}

unsafe fn show_settings(app: &App) {
    ShowWindow(app.main_window, SW_SHOW);
    UpdateWindow(app.main_window);
}

unsafe fn tray_menu(app: &mut App) {
    let menu = CreatePopupMenu();
    if menu.is_null() {
        return;
    }
    let settings = wide("Configuración");
    let playback = wide(if app.paused { "Reanudar" } else { "Pausar" });
    let exit = wide("Salir");
    AppendMenuW(menu, MF_STRING, MENU_SETTINGS, settings.as_ptr());
    AppendMenuW(menu, MF_STRING, MENU_PAUSE, playback.as_ptr());
    AppendMenuW(menu, MF_STRING, MENU_EXIT, exit.as_ptr());
    let mut point: POINT = zeroed();
    GetCursorPos(&mut point);
    SetForegroundWindow(app.main_window);
    let selected = TrackPopupMenu(
        menu,
        TPM_RETURNCMD | TPM_RIGHTBUTTON,
        point.x,
        point.y,
        0,
        app.main_window,
        null(),
    );
    DestroyMenu(menu);
    match selected as usize {
        MENU_SETTINGS => show_settings(app),
        MENU_PAUSE => {
            app.paused = !app.paused;
            if !app.wallpaper.is_null() {
                if app.paused {
                    ShowWindow(app.wallpaper, SW_HIDE);
                } else {
                    ShowWindow(app.wallpaper, SW_SHOW);
                }
            }
        }
        MENU_EXIT => {
            if app.tray_active {
                Shell_NotifyIconW(NIM_DELETE, &app.tray);
                app.tray_active = false;
            }
            if !app.wallpaper.is_null() {
                DestroyWindow(app.wallpaper);
                app.wallpaper = null_mut();
            }
            DestroyWindow(app.main_window);
        }
        _ => {}
    }
}

unsafe fn choose_gifs(app: &mut App) {
    sync_selected_gif(app);
    let mut buffer = vec![0u16; 65_536];
    let filter: Vec<u16> = "GIF (*.gif)\0*.gif\0Todos los archivos\0*.*\0\0"
        .encode_utf16()
        .collect();
    let mut dialog: OPENFILENAMEW = zeroed();
    dialog.lStructSize = size_of::<OPENFILENAMEW>() as u32;
    dialog.hwndOwner = app.main_window;
    dialog.lpstrFilter = filter.as_ptr();
    dialog.lpstrFile = buffer.as_mut_ptr();
    dialog.nMaxFile = buffer.len() as u32;
    dialog.Flags = OFN_EXPLORER | OFN_ALLOWMULTISELECT | OFN_FILEMUSTEXIST | OFN_PATHMUSTEXIST;
    if GetOpenFileNameW(&mut dialog) == 0 {
        if CommDlgExtendedError() != 0 {
            show_error(app.main_window, "No se pudo abrir el selector de archivos.");
        }
        return;
    }

    let paths = parse_selected_paths(&buffer);
    for path in paths {
        if !app.settings.gifs.iter().any(|existing| existing == &path) {
            app.settings.gifs.push(path);
        }
    }
    refresh_list(app);
}

fn parse_selected_paths(buffer: &[u16]) -> Vec<String> {
    let parts: Vec<String> = buffer
        .split(|unit| *unit == 0)
        .take_while(|part| !part.is_empty())
        .map(String::from_utf16_lossy)
        .collect();
    if parts.is_empty() {
        return Vec::new();
    }
    if parts.len() == 1 {
        vec![parts[0].clone()]
    } else {
        let directory = PathBuf::from(&parts[0]);
        parts[1..]
            .iter()
            .map(|file| directory.join(file).to_string_lossy().into_owned())
            .collect()
    }
}

fn selected_gif_index(settings: &Settings) -> usize {
    settings
        .selected_gif
        .as_ref()
        .and_then(|path| settings.gifs.iter().position(|gif| gif == path))
        .unwrap_or(0)
}

unsafe fn remove_selected_gif(app: &mut App) {
    let selected = SendMessageW(app.list_box, LB_GETCURSEL, 0, 0);
    if selected >= 0 && (selected as usize) < app.settings.gifs.len() {
        let removed = app.settings.gifs[selected as usize].clone();
        app.settings.gifs.remove(selected as usize);
        if app.settings.selected_gif.as_ref() == Some(&removed) {
            app.settings.selected_gif = app
                .settings
                .gifs
                .get((selected as usize).min(app.settings.gifs.len().saturating_sub(1)))
                .cloned();
        }
        refresh_list(app);
    }
}

unsafe fn apply_settings(app: &mut App) {
    sync_selected_gif(app);
    let mut text = [0u16; 32];
    let length = GetWindowTextW(app.interval_edit, text.as_mut_ptr(), text.len() as i32);
    let interval = String::from_utf16_lossy(&text[..length.max(0) as usize])
        .trim()
        .parse::<u32>();
    let interval = match interval {
        Ok(value) if (1..=86_400).contains(&value) => value,
        _ => {
            show_error(
                app.main_window,
                "El intervalo debe ser un número entre 1 y 86400 segundos.",
            );
            return;
        }
    };
    let previous_startup = app.settings.start_with_windows;
    let start_with_windows =
        SendMessageW(app.startup_checkbox, BM_GETCHECK, 0, 0) as u32 == BST_CHECKED;
    app.settings.interval_seconds = interval;
    app.settings.rotate_playlist =
        SendMessageW(app.rotate_checkbox, BM_GETCHECK, 0, 0) as u32 == BST_CHECKED;
    if let Err(error) = sync_startup(start_with_windows) {
        SendMessageW(
            app.startup_checkbox,
            BM_SETCHECK,
            if previous_startup {
                BST_CHECKED as usize
            } else {
                0
            },
            0,
        );
        show_error(app.main_window, &error);
        return;
    }
    app.settings.start_with_windows = start_with_windows;
    if let Err(error) = save_settings(&app.settings) {
        let message = if sync_startup(previous_startup).is_ok() {
            error
        } else {
            format!("{error}\nNo se pudo restaurar la opción de inicio anterior.")
        };
        app.settings.start_with_windows = previous_startup;
        SendMessageW(
            app.startup_checkbox,
            BM_SETCHECK,
            if previous_startup {
                BST_CHECKED as usize
            } else {
                0
            },
            0,
        );
        show_error(app.main_window, &message);
        return;
    }
    if app.settings.gifs.is_empty() {
        show_error(
            app.main_window,
            "Opciones guardadas. Agrega al menos un GIF para iniciar la reproducción.",
        );
        return;
    }
    match start_playback(app) {
        Ok(()) if app.tray_active => {
            ShowWindow(app.main_window, SW_HIDE);
        }
        Ok(()) => {}
        Err(error) => show_error(app.main_window, &error),
    }
}

unsafe fn initialize_controls(hwnd: HWND, app: &mut App) {
    let visible_child = WS_CHILD | WS_VISIBLE;
    create_control(
        hwnd,
        "STATIC",
        "GIF para el escritorio",
        visible_child,
        (18, 14, 230, 22),
        0,
    );
    app.list_box = create_control(
        hwnd,
        "LISTBOX",
        "",
        visible_child | WS_BORDER | WS_TABSTOP | LBS_NOTIFY as u32,
        (18, 42, 444, 210),
        ID_LIST,
    );
    create_control(
        hwnd,
        "BUTTON",
        "Agregar GIF",
        visible_child,
        (18, 264, 110, 30),
        ID_ADD,
    );
    create_control(
        hwnd,
        "BUTTON",
        "Quitar",
        visible_child,
        (138, 264, 90, 30),
        ID_REMOVE,
    );
    create_control(
        hwnd,
        "STATIC",
        "Cambiar GIF cada (segundos):",
        visible_child,
        (18, 315, 220, 24),
        0,
    );
    app.interval_edit = create_control(
        hwnd,
        "EDIT",
        "",
        visible_child | WS_BORDER | WS_TABSTOP | ES_NUMBER as u32,
        (245, 311, 80, 28),
        ID_INTERVAL,
    );
    create_control(
        hwnd,
        "BUTTON",
        "Guardar y ejecutar",
        visible_child,
        (330, 308, 132, 34),
        ID_START,
    );
    app.rotate_checkbox = create_control(
        hwnd,
        "BUTTON",
        "Rotar automáticamente entre todos los GIF",
        visible_child | WS_TABSTOP | BS_AUTOCHECKBOX as u32,
        (18, 351, 400, 24),
        ID_ROTATE,
    );
    app.startup_checkbox = create_control(
        hwnd,
        "BUTTON",
        "Iniciar con Windows",
        visible_child | WS_TABSTOP | BS_AUTOCHECKBOX as u32,
        (18, 380, 300, 24),
        ID_STARTUP,
    );
    let interval = wide(&app.settings.interval_seconds.to_string());
    SetWindowTextW(app.interval_edit, interval.as_ptr());
    SendMessageW(
        app.rotate_checkbox,
        BM_SETCHECK,
        if app.settings.rotate_playlist {
            BST_CHECKED as usize
        } else {
            0
        },
        0,
    );
    SendMessageW(
        app.startup_checkbox,
        BM_SETCHECK,
        if app.settings.start_with_windows {
            BST_CHECKED as usize
        } else {
            0
        },
        0,
    );
    refresh_list(app);
}

unsafe extern "system" fn main_window_proc(
    hwnd: HWND,
    message: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> isize {
    let app_ptr = APP;
    if app_ptr.is_null() {
        return DefWindowProcW(hwnd, message, wparam, lparam);
    }
    let app = &mut *app_ptr;
    match message {
        WM_CREATE => {
            app.main_window = hwnd;
            initialize_controls(hwnd, app);
            if let Err(error) = add_tray_icon(app) {
                show_error(hwnd, &error);
            }
            0
        }
        WM_COMMAND => {
            match wparam & 0xffff {
                ID_ADD => choose_gifs(app),
                ID_REMOVE => remove_selected_gif(app),
                ID_START => apply_settings(app),
                _ => {}
            }
            0
        }
        WM_CLOSE => {
            if app.tray_active {
                ShowWindow(hwnd, SW_HIDE);
            } else {
                DestroyWindow(hwnd);
            }
            0
        }
        WM_DESTROY => {
            if app.tray_active {
                Shell_NotifyIconW(NIM_DELETE, &app.tray);
                app.tray_active = false;
            }
            if !app.wallpaper.is_null() {
                DestroyWindow(app.wallpaper);
                app.wallpaper = null_mut();
            }
            PostQuitMessage(0);
            0
        }
        TRAY_MESSAGE => {
            if lparam as u32 == WM_RBUTTONUP || lparam as u32 == WM_LBUTTONUP {
                tray_menu(app);
            }
            0
        }
        _ => DefWindowProcW(hwnd, message, wparam, lparam),
    }
}

unsafe extern "system" fn wallpaper_window_proc(
    hwnd: HWND,
    message: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> isize {
    match message {
        WM_PAINT => {
            let app = &mut *APP;
            let mut paint: PAINTSTRUCT = zeroed();
            let hdc = BeginPaint(hwnd, &mut paint);
            let mut client: RECT = zeroed();
            GetClientRect(hwnd, &mut client);
            let width = (client.right - client.left).max(1);
            let height = (client.bottom - client.top).max(1);
            if ensure_back_buffer(app, hdc, width, height) {
                if render_wallpaper(app, app.back_buffer_dc, width, height) {
                    if BitBlt(hdc, 0, 0, width, height, app.back_buffer_dc, 0, 0, SRCCOPY) == 0
                        && !app.back_buffer_error_shown
                    {
                        show_error(
                            app.main_window,
                            "No se pudo copiar el fotograma al escritorio.",
                        );
                        app.back_buffer_error_shown = true;
                    }
                } else if !app.back_buffer_error_shown {
                    show_error(app.main_window, "No se pudo dibujar el fotograma GIF.");
                    app.back_buffer_error_shown = true;
                }
            } else {
                if !app.back_buffer_error_shown {
                    show_error(
                        app.main_window,
                        "No se pudo crear el búfer de imagen del escritorio.",
                    );
                    app.back_buffer_error_shown = true;
                }
                render_wallpaper(app, hdc, width, height);
            }
            EndPaint(hwnd, &paint);
            0
        }
        WM_ERASEBKGND => 1,
        WM_DESTROY => {
            release_back_buffer(&mut *APP);
            (*APP).wallpaper = null_mut();
            0
        }
        WM_TIMER => {
            let app = &mut *APP;
            if app.paused || app.image.is_null() {
                return 0;
            }
            if wparam == FRAME_TIMER {
                app.frame_index = (app.frame_index + 1) % app.frame_count;
                GdipImageSelectActiveFrame(app.image, &FrameDimensionTime, app.frame_index);
                let delay = app
                    .frame_delays
                    .get(app.frame_index as usize)
                    .copied()
                    .unwrap_or(100);
                SetTimer(hwnd, FRAME_TIMER, delay, None);
                InvalidateRect(hwnd, null(), 0);
            } else if wparam == PLAYLIST_TIMER
                && app.settings.rotate_playlist
                && app.settings.gifs.len() > 1
            {
                let next = (app.gif_index + 1) % app.settings.gifs.len();
                if let Err(error) = open_gif(app, next) {
                    show_error(app.main_window, &error);
                }
            }
            0
        }
        _ => DefWindowProcW(hwnd, message, wparam, lparam),
    }
}

unsafe fn register_window_class(
    name: &str,
    procedure: windows_sys::Win32::UI::WindowsAndMessaging::WNDPROC,
) {
    let class_name = wide(name);
    let instance = GetModuleHandleW(null());
    let window_class = WNDCLASSW {
        style: 0,
        lpfnWndProc: procedure,
        cbClsExtra: 0,
        cbWndExtra: 0,
        hInstance: instance,
        hIcon: {
            let icon = LoadIconW(instance, icon_resource_id());
            if icon.is_null() {
                LoadIconW(null_mut(), IDI_APPLICATION)
            } else {
                icon
            }
        },
        hCursor: LoadCursorW(null_mut(), IDC_ARROW),
        hbrBackground: null_mut(),
        lpszMenuName: null(),
        lpszClassName: class_name.as_ptr(),
    };
    RegisterClassW(&window_class);
}

unsafe fn run() -> Result<(), String> {
    let settings = load_settings()?;
    let startup_error = sync_startup(settings.start_with_windows).err();
    let mut token = 0usize;
    let startup = GdiplusStartupInput {
        GdiplusVersion: 1,
        DebugEventCallback: 0,
        SuppressBackgroundThread: 0,
        SuppressExternalCodecs: 0,
    };
    if GdiplusStartup(&mut token, &startup, null_mut()) != 0 {
        return Err("No se pudo iniciar el decodificador de imágenes de Windows.".to_string());
    }
    let mut app = Box::new(App {
        settings,
        main_window: null_mut(),
        list_box: null_mut(),
        interval_edit: null_mut(),
        rotate_checkbox: null_mut(),
        startup_checkbox: null_mut(),
        wallpaper: null_mut(),
        tray: zeroed(),
        tray_active: false,
        gdiplus_token: token,
        image: null_mut(),
        frame_count: 1,
        frame_index: 0,
        frame_delays: vec![100],
        gif_index: 0,
        back_buffer_dc: null_mut(),
        back_buffer_bitmap: null_mut(),
        back_buffer_previous: null_mut(),
        back_buffer_width: 0,
        back_buffer_height: 0,
        back_buffer_error_shown: false,
        paused: false,
    });
    APP = &mut *app;

    register_window_class(CLASS_MAIN, Some(main_window_proc));
    register_window_class(CLASS_WALLPAPER, Some(wallpaper_window_proc));
    let class_name = wide(CLASS_MAIN);
    let title = wide(APP_NAME);
    let hwnd = CreateWindowExW(
        0,
        class_name.as_ptr(),
        title.as_ptr(),
        WS_OVERLAPPEDWINDOW & !(WS_THICKFRAME | WS_MAXIMIZEBOX),
        100,
        100,
        480,
        465,
        null_mut(),
        null_mut(),
        GetModuleHandleW(null()),
        null(),
    );
    if hwnd.is_null() {
        GdiplusShutdown(token);
        return Err("No se pudo crear la ventana de configuración.".to_string());
    }

    if app.settings.gifs.is_empty() {
        ShowWindow(hwnd, SW_SHOW);
        UpdateWindow(hwnd);
    } else {
        if let Err(error) = start_playback(&mut app) {
            show_error(hwnd, &error);
        }
        if !app.tray_active {
            ShowWindow(hwnd, SW_SHOW);
        }
    }
    if let Some(error) = startup_error {
        show_error(hwnd, &error);
    }

    let mut message = zeroed();
    while GetMessageW(&mut message, null_mut(), 0, 0) > 0 {
        TranslateMessage(&message);
        DispatchMessageW(&message);
    }

    if !app.image.is_null() {
        GdipDisposeImage(app.image);
    }
    GdiplusShutdown(app.gdiplus_token);
    APP = null_mut();
    Ok(())
}

fn main() {
    unsafe {
        if let Err(error) = run() {
            show_error(null_mut(), &error);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{parse_selected_paths, selected_gif_index, Settings};

    fn encoded(parts: &[&str]) -> Vec<u16> {
        let mut result = Vec::new();
        for part in parts {
            result.extend(part.encode_utf16());
            result.push(0);
        }
        result.push(0);
        result
    }

    #[test]
    fn parses_one_full_path() {
        let paths = parse_selected_paths(&encoded(&[r"C:\Gifs\one.gif"]));
        assert_eq!(paths, vec![r"C:\Gifs\one.gif"]);
    }

    #[test]
    fn joins_directory_with_multiple_selected_names() {
        let paths = parse_selected_paths(&encoded(&[r"C:\Gifs", "one.gif", "two.gif"]));
        assert_eq!(paths, vec![r"C:\Gifs\one.gif", r"C:\Gifs\two.gif"]);
    }

    #[test]
    fn existing_settings_default_to_selected_gif_only() {
        let settings: Settings = serde_json::from_str(
            r#"{"gifs":["C:\\Gifs\\one.gif","C:\\Gifs\\two.gif"],"interval_seconds":30}"#,
        )
        .unwrap();
        assert!(!settings.rotate_playlist);
        assert!(settings.start_with_windows);
        assert_eq!(selected_gif_index(&settings), 0);
    }

    #[test]
    fn starts_with_the_selected_gif_when_playlist_is_disabled() {
        let settings = Settings {
            gifs: vec!["first.gif".into(), "second.gif".into()],
            interval_seconds: 30,
            rotate_playlist: false,
            selected_gif: Some("second.gif".into()),
            start_with_windows: false,
        };
        assert_eq!(selected_gif_index(&settings), 1);
    }
}
