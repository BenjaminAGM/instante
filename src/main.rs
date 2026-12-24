//! Instante: guarda los últimos segundos de tu partida al pulsar una tecla o detectar kills/rondas.
#![windows_subsystem = "windows"]

mod aac;
mod audio;
mod aviso;
mod buffer;
mod captura;
mod codificador;
mod config;
mod dibujo;
mod edicion;
mod editor;
mod escuadra;
mod guardar;
mod juego;
mod jugadas;
mod motor;
mod tecla;
mod ventana;
mod version;

use std::time::Duration;
use windows::core::{w, HSTRING, PCWSTR};
use windows::Win32::Foundation::{GetLastError, ERROR_ALREADY_EXISTS, LPARAM, WPARAM};
use windows::Win32::Media::MediaFoundation::{MFStartup, MFSTARTUP_LITE, MF_VERSION};
use windows::Win32::System::Com::{CoInitializeEx, COINIT_APARTMENTTHREADED};
use windows::Win32::System::Threading::{
    CreateMutexW, OpenProcess, WaitForSingleObject, PROCESS_SYNCHRONIZE,
};
use windows::Win32::UI::HiDpi::{
    SetProcessDpiAwarenessContext, DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2,
};
use windows::Win32::UI::WindowsAndMessaging::{
    FindWindowW, GetWindowThreadProcessId, MessageBoxW, PostMessageW, MB_ICONINFORMATION, WM_COMMAND,
};

fn decir(mensaje: &str) {
    println!("{mensaje}");
    unsafe {
        MessageBoxW(None, &HSTRING::from(mensaje), w!("Instante"), MB_ICONINFORMATION);
    }
}

fn cerrar_la_otra() {
    unsafe {
        let Ok(h) = FindWindowW(ventana::CLASE, PCWSTR::null()) else { return };
        let mut pid = 0;
        GetWindowThreadProcessId(h, Some(&mut pid));
        let proceso = OpenProcess(PROCESS_SYNCHRONIZE, false, pid);
        let _ = PostMessageW(h, WM_COMMAND, WPARAM(ventana::ID_SALIR), LPARAM(0));
        if let Ok(p) = proceso {
            WaitForSingleObject(p, 5000);
        }
    }
}

fn main() {
    unsafe {
        let _ = SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
    }
    let mut config = config::Config::cargar();
    let modo = match config.argumentos() {
        Ok(m) => m,
        Err(m) => return decir(&m),
    };

    if modo.salir {
        return cerrar_la_otra();
    }

    let aparte = modo.recortar.is_some() || modo.unir.is_some() || modo.galeria;
    let _unica = if modo.prueba.is_none() && !modo.doble && !aparte {
        unsafe {
            let m = CreateMutexW(None, false, w!("InstanteUnica"));
            if GetLastError() == ERROR_ALREADY_EXISTS {
                if let Ok(h) = FindWindowW(ventana::CLASE, PCWSTR::null()) {
                    let _ = PostMessageW(h, ventana::WM_MOSTRAR, WPARAM(0), LPARAM(0));
                }
                return;
            }
            m.ok()
        }
    } else {
        None
    };

    unsafe {
        let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
        if let Err(e) = MFStartup(MF_VERSION, MFSTARTUP_LITE) {
            return decir(&format!(
                "Falta Media Foundation (en Windows N instala el paquete multimedia): {e}"
            ));
        }
    }

    let herramienta = if modo.galeria {
        Some(editor::galeria())
    } else if let Some(r) = modo.recortar {
        Some(editor::recortar(r))
    } else {
        modo.unir.map(editor::unir_escuadra)
    };
    if let Some(r) = herramienta {
        if let Err(e) = r {
            decir(&format!("No se pudo abrir la ventana: {}", e.message()));
        }
        return;
    }

    let oculto = modo.oculto || config.oculto;
    let app = motor::App::nueva(config, modo.doble, modo.desfase_ms);
    app.arrancar();

    if let Some(c) = &modo.escuadra {
        if let Err(e) = app.entrar_en_escuadra(c) {
            return decir(&e);
        }
    }

    if let Some(seg) = modo.prueba {
        std::thread::sleep(Duration::from_secs(seg as u64));
        println!("Memoria circular: {:.1} MB", app.en_memoria().1);
        std::process::exit(if app.guardar_ahora() { 0 } else { 1 });
    }

    if let Err(e) = ventana::ejecutar(app, oculto) {
        decir(&format!("No se pudo abrir la ventana: {}", e.message()));
    }
}
