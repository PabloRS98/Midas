//! Minimal ES/EN i18n lookup helpers for Midas v2.0.

/// Translate a key into Spanish (`es`, default) or English (`en`).
pub fn t<'a>(key: &'a str, lang: &str) -> &'a str {
    let en = lang.eq_ignore_ascii_case("en");
    match key {
        "app.name" => "Midas",
        "nav.dashboard" => {
            if en {
                "Dashboard"
            } else {
                "Inicio"
            }
        }
        "nav.assets" => {
            if en {
                "Portfolio"
            } else {
                "Cartera"
            }
        }
        "nav.operations" => {
            if en {
                "Operations"
            } else {
                "Operaciones"
            }
        }
        "nav.transactions" => {
            if en {
                "Transactions"
            } else {
                "Movimientos"
            }
        }
        "nav.budgets" => {
            if en {
                "Budgets"
            } else {
                "Presupuestos"
            }
        }
        "nav.goals" => {
            if en {
                "Goals"
            } else {
                "Metas"
            }
        }
        "nav.recurring" => {
            if en {
                "Recurring"
            } else {
                "Recurrentes"
            }
        }
        "nav.calendar" => {
            if en {
                "Calendar"
            } else {
                "Calendario"
            }
        }
        "nav.shared" => {
            if en {
                "Shared"
            } else {
                "Compartidos"
            }
        }
        "nav.analysis" => {
            if en {
                "Analysis"
            } else {
                "Análisis"
            }
        }
        "nav.rebalance" => {
            if en {
                "Rebalance"
            } else {
                "Rebalanceo"
            }
        }
        "nav.fiscal" => {
            if en {
                "Taxes"
            } else {
                "Fiscalidad"
            }
        }
        "nav.fire" => "FIRE",
        "nav.settings" => {
            if en {
                "Settings"
            } else {
                "Ajustes"
            }
        }
        "nav.logout" => {
            if en {
                "Sign out"
            } else {
                "Salir"
            }
        }
        "auth.login" => {
            if en {
                "Sign in"
            } else {
                "Entrar"
            }
        }
        "auth.invalid" => {
            if en {
                "Invalid credentials"
            } else {
                "Credenciales inválidas"
            }
        }
        "auth.rate_limited" => {
            if en {
                "Too many attempts. Try again later."
            } else {
                "Demasiados intentos. Prueba más tarde."
            }
        }
        "common.save" => {
            if en {
                "Save"
            } else {
                "Guardar"
            }
        }
        "common.cancel" => {
            if en {
                "Cancel"
            } else {
                "Cancelar"
            }
        }
        "common.delete" => {
            if en {
                "Delete"
            } else {
                "Eliminar"
            }
        }
        "common.edit" => {
            if en {
                "Edit"
            } else {
                "Editar"
            }
        }
        "common.confirm" => {
            if en {
                "Confirm"
            } else {
                "Confirmar"
            }
        }
        "common.search" => {
            if en {
                "Search"
            } else {
                "Buscar"
            }
        }
        "common.export" => {
            if en {
                "Export"
            } else {
                "Exportar"
            }
        }
        "common.import" => {
            if en {
                "Import"
            } else {
                "Importar"
            }
        }
        _ => key,
    }
}
