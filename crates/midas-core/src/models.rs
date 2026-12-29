use chrono::{NaiveDate, NaiveDateTime};
use rust_decimal::Decimal;
use serde::{Deserialize, Serialize};

/// Granular per-user module visibility flags stored as JSON in `usuarios.visible_modules`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct UserModules {
    pub inversiones: bool,
    pub movimientos: bool,
    pub presupuestos: bool,
    pub recurrentes: bool,
    pub metas: bool,
    pub pasivos: bool,
    pub compartidos: bool,
    pub rebalanceo: bool,
    pub fiscalidad: bool,
    pub fire: bool,
    pub voz_ia: bool,
}

impl UserModules {
    /// Preset: *Solo Finanzas Personales*
    pub fn personal_finance() -> Self {
        Self {
            inversiones: false,
            movimientos: true,
            presupuestos: true,
            recurrentes: true,
            metas: true,
            pasivos: true,
            compartidos: true,
            rebalanceo: false,
            fiscalidad: false,
            fire: false,
            voz_ia: true,
        }
    }

    /// Preset: *Solo Inversión y Patrimonio*
    pub fn investments_only() -> Self {
        Self {
            inversiones: true,
            movimientos: false,
            presupuestos: false,
            recurrentes: false,
            metas: false,
            pasivos: false,
            compartidos: false,
            rebalanceo: true,
            fiscalidad: true,
            fire: true,
            voz_ia: true,
        }
    }

    /// Preset: *Completo*
    pub fn full() -> Self {
        Self {
            inversiones: true,
            movimientos: true,
            presupuestos: true,
            recurrentes: true,
            metas: true,
            pasivos: true,
            compartidos: true,
            rebalanceo: true,
            fiscalidad: true,
            fire: true,
            voz_ia: true,
        }
    }

    /// Safe default for users migrated from v1.0 so their UI remains clean.
    pub fn v1_migrated_default() -> Self {
        Self {
            inversiones: true,
            movimientos: true,
            presupuestos: true,
            recurrentes: true,
            metas: false,
            pasivos: false,
            compartidos: false,
            rebalanceo: true,
            fiscalidad: false,
            fire: false,
            voz_ia: true,
        }
    }

    pub fn from_preset(name: &str) -> Option<Self> {
        match name.trim().to_ascii_lowercase().as_str() {
            "personal" | "personal_finance" | "finanzas" => Some(Self::personal_finance()),
            "investments" | "investments_only" | "inversiones" => Some(Self::investments_only()),
            "full" | "completo" => Some(Self::full()),
            "v1" | "v1_migrated_default" => Some(Self::v1_migrated_default()),
            _ => None,
        }
    }
}

impl Default for UserModules {
    fn default() -> Self {
        Self::full()
    }
}

/// Fine-grained asset classification introduced in v2.0.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AssetSubtype {
    CuentaBancaria,
    CuentaRemunerada,
    Accion,
    Etf,
    Fondo,
    RentaFija,
    Cripto,
    PlanPensiones,
    InmuebleOtro,
    PasivoDeuda,
}

impl AssetSubtype {
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::CuentaBancaria => "cuenta_bancaria",
            Self::CuentaRemunerada => "cuenta_remunerada",
            Self::Accion => "accion",
            Self::Etf => "etf",
            Self::Fondo => "fondo",
            Self::RentaFija => "renta_fija",
            Self::Cripto => "cripto",
            Self::PlanPensiones => "plan_pensiones",
            Self::InmuebleOtro => "inmueble_otro",
            Self::PasivoDeuda => "pasivo_deuda",
        }
    }

    pub fn parse(s: &str) -> Option<Self> {
        match s.trim().to_ascii_lowercase().as_str() {
            "cuenta_bancaria" | "bank" | "cuenta" => Some(Self::CuentaBancaria),
            "cuenta_remunerada" | "savings" | "remunerada" => Some(Self::CuentaRemunerada),
            "accion" | "stock" | "equity" | "acciones" => Some(Self::Accion),
            "etf" => Some(Self::Etf),
            "fondo" | "fund" | "mutual_fund" => Some(Self::Fondo),
            "renta_fija" | "bond" | "bonds" | "bono" => Some(Self::RentaFija),
            "cripto" | "crypto" | "cryptocurrency" => Some(Self::Cripto),
            "plan_pensiones" | "pension" | "pp" => Some(Self::PlanPensiones),
            "inmueble_otro" | "real_estate" | "other" | "otro" | "inmueble" => {
                Some(Self::InmuebleOtro)
            }
            "pasivo_deuda" | "liability" | "debt" | "pasivo" | "deuda" | "hipoteca" => {
                Some(Self::PasivoDeuda)
            }
            _ => None,
        }
    }

    /// Infer a v2 `AssetSubtype` from a legacy v1 `asset_type` and asset name.
    pub fn classify_from_v1(asset_type: &str, name: &str) -> Self {
        let t = asset_type.trim().to_ascii_lowercase();
        let n = name.trim().to_ascii_lowercase();

        if n.contains("hipoteca")
            || n.contains("prestamo")
            || n.contains("préstamo")
            || n.contains("deuda")
            || t.contains("pasivo")
            || t.contains("debt")
            || t.contains("liab")
        {
            return Self::PasivoDeuda;
        }
        if n.contains("plan de pensiones") || n.contains("pension") || t.contains("pension") {
            return Self::PlanPensiones;
        }
        if t.contains("cripto")
            || t.contains("crypto")
            || n.contains("bitcoin")
            || n.contains("ethereum")
        {
            return Self::Cripto;
        }
        if t.contains("etf") || n.contains("etf") {
            return Self::Etf;
        }
        if t.contains("fondo")
            || t.contains("fund")
            || n.contains("indexado")
            || n.contains("fondo")
        {
            return Self::Fondo;
        }
        if t.contains("bono") || t.contains("bond") || t.contains("fija") || n.contains("letras") {
            return Self::RentaFija;
        }
        if t.contains("cash") || t.contains("efectivo") || t.contains("cuenta") {
            if n.contains("remunerada")
                || n.contains("ahorro")
                || n.contains("deposito")
                || n.contains("depósito")
            {
                return Self::CuentaRemunerada;
            }
            return Self::CuentaBancaria;
        }
        if t.contains("inmueble")
            || t.contains("real")
            || t.contains("manual")
            || t.contains("otro")
            || t.contains("other")
        {
            return Self::InmuebleOtro;
        }
        Self::Accion
    }
}

/// Portfolio operation types.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum OperationType {
    Compra,
    Venta,
    Dividendo,
    Interes,
    Staking,
    Split,
    Traspaso,
}

impl OperationType {
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::Compra => "compra",
            Self::Venta => "venta",
            Self::Dividendo => "dividendo",
            Self::Interes => "interes",
            Self::Staking => "staking",
            Self::Split => "split",
            Self::Traspaso => "traspaso",
        }
    }

    pub fn parse(s: &str) -> Option<Self> {
        match s.trim().to_ascii_lowercase().as_str() {
            "compra" | "buy" => Some(Self::Compra),
            "venta" | "sell" => Some(Self::Venta),
            "dividendo" | "dividend" | "div" => Some(Self::Dividendo),
            "interes" | "interés" | "interest" => Some(Self::Interes),
            "staking" | "stake" | "reward" => Some(Self::Staking),
            "split" => Some(Self::Split),
            "traspaso" | "transfer" => Some(Self::Traspaso),
            _ => None,
        }
    }
}

/// Cashflow transaction type.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TransactionType {
    Income,
    Expense,
    Transfer,
}

impl TransactionType {
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::Income => "income",
            Self::Expense => "expense",
            Self::Transfer => "transfer",
        }
    }

    pub fn parse(s: &str) -> Option<Self> {
        match s.trim().to_ascii_lowercase().as_str() {
            "income" | "ingreso" => Some(Self::Income),
            "expense" | "gasto" => Some(Self::Expense),
            "transfer" | "transferencia" | "traspaso" => Some(Self::Transfer),
            _ => None,
        }
    }
}

/// Recurring frequency period.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RecurringPeriod {
    Weekly,
    Biweekly,
    Monthly,
    Bimonthly,
    Quarterly,
    Semiannual,
    Annual,
}

impl RecurringPeriod {
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::Weekly => "weekly",
            Self::Biweekly => "biweekly",
            Self::Monthly => "monthly",
            Self::Bimonthly => "bimonthly",
            Self::Quarterly => "quarterly",
            Self::Semiannual => "semiannual",
            Self::Annual => "annual",
        }
    }

    pub fn parse(s: &str) -> Option<Self> {
        match s.trim().to_ascii_lowercase().as_str() {
            "weekly" | "semanal" => Some(Self::Weekly),
            "biweekly" | "quincenal" => Some(Self::Biweekly),
            "monthly" | "mensual" => Some(Self::Monthly),
            "bimonthly" | "bimestral" => Some(Self::Bimonthly),
            "quarterly" | "trimestral" => Some(Self::Quarterly),
            "semiannual" | "semestral" => Some(Self::Semiannual),
            "annual" | "yearly" | "anual" => Some(Self::Annual),
            _ => None,
        }
    }

    pub fn from_interval_months(months: i32) -> Self {
        match months {
            2 => Self::Bimonthly,
            3 => Self::Quarterly,
            6 => Self::Semiannual,
            12 => Self::Annual,
            _ => Self::Monthly,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct User {
    pub id: i64,
    pub nombre: String,
    pub password_hash: Option<String>,
    pub is_admin: bool,
    pub lang: String,
    pub tema: String,
    pub visible_modules: UserModules,
    pub custom_colors: Option<String>,
    pub budget_mode: String,
    pub onboarding_done: bool,
    pub session_version: i64,
    pub telegram_chat_id: Option<String>,
    pub telegram_prefs: Option<String>,
    pub privacy_hide_pct: bool,
    pub created_at: NaiveDateTime,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Account {
    pub id: i64,
    pub usuario_id: i64,
    pub name: String,
    pub kind: String,
    pub balance_mode: String,
    pub initial_balance: Decimal,
    pub currency: String,
    pub apy: Option<Decimal>,
    pub deleted_at: Option<String>,
    pub created_at: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Asset {
    pub id: i64,
    pub usuario_id: i64,
    pub name: String,
    pub asset_type: String,
    pub asset_subtype: AssetSubtype,
    pub currency: String,
    pub ticker: Option<String>,
    pub isin: Option<String>,
    pub region: Option<String>,
    pub sector: Option<String>,
    pub exposure_currency: Option<String>,
    pub quantity: Option<Decimal>,
    pub current_price: Option<Decimal>,
    pub last_price_update: Option<String>,
    pub manual_value: Option<Decimal>,
    pub previous_close: Option<Decimal>,
    pub avg_cost_override: Option<Decimal>,
    pub account_id: Option<i64>,
    pub apy: Option<Decimal>,
    pub deleted_at: Option<String>,
    pub created_at: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Operation {
    pub id: i64,
    pub asset_id: i64,
    pub account_id: Option<i64>,
    pub op_type: OperationType,
    pub date: NaiveDate,
    pub quantity: Decimal,
    pub unit_price: Decimal,
    pub fee: Decimal,
    pub withholding_tax: Decimal,
    pub fx_rate_to_base: Option<Decimal>,
    pub split_ratio: Option<Decimal>,
    pub target_account_id: Option<i64>,
    pub notes: Option<String>,
    pub status: String,
    pub source: String,
    pub import_hash: Option<String>,
    pub created_at: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Category {
    pub id: i64,
    pub usuario_id: i64,
    pub name: String,
    pub keywords: String,
    pub budget_limit: Option<Decimal>,
    pub parent_id: Option<i64>,
    pub color: Option<String>,
    pub rollover_enabled: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Transaction {
    pub id: i64,
    pub usuario_id: i64,
    pub date: NaiveDate,
    pub tx_type: TransactionType,
    pub category_id: Option<i64>,
    pub amount: Decimal,
    pub description: String,
    pub status: String,
    pub source: String,
    pub account_id: Option<i64>,
    pub transfer_pair_id: Option<i64>,
    pub original_amount: Option<Decimal>,
    pub original_currency: Option<String>,
    pub fx_rate: Option<Decimal>,
    pub notes: Option<String>,
    pub deleted_at: Option<String>,
    pub created_at: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RecurringTransaction {
    pub id: i64,
    pub usuario_id: i64,
    pub name: String,
    pub tx_type: TransactionType,
    pub amount: Decimal,
    pub currency: String,
    pub category_id: Option<i64>,
    pub interval_months: i32,
    pub recurring_period: RecurringPeriod,
    pub day_of_month: i32,
    pub start_date: NaiveDate,
    pub active: bool,
    pub last_generated: Option<NaiveDate>,
    pub last_expected_amount: Option<Decimal>,
    pub price_change_alert: bool,
    pub created_at: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct NetWorthSnapshot {
    pub id: i64,
    pub usuario_id: i64,
    pub date: NaiveDate,
    pub total_value: Decimal,
    pub manual_value: Option<Decimal>,
    pub source: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct WatchlistItem {
    pub id: i64,
    pub usuario_id: i64,
    pub ticker: String,
    pub name: String,
    pub asset_type: String,
    pub currency: String,
    pub current_price: Option<Decimal>,
    pub previous_close: Option<Decimal>,
    pub last_price_update: Option<String>,
    pub created_at: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Alerta {
    pub id: i64,
    pub usuario_id: i64,
    pub asset_id: i64,
    pub tipo: String,
    pub valor: Decimal,
    pub activa: bool,
    pub ultimo_disparo: Option<String>,
    pub created_at: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PesoObjetivo {
    pub id: i64,
    pub usuario_id: i64,
    pub asset_id: i64,
    pub porcentaje: Decimal,
    pub created_at: String,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn user_modules_presets_and_serde() {
        let pf = UserModules::personal_finance();
        assert!(!pf.inversiones && pf.movimientos && pf.presupuestos);

        let inv = UserModules::investments_only();
        assert!(inv.inversiones && !inv.movimientos && inv.fiscalidad && inv.fire);

        let full = UserModules::full();
        assert!(full.inversiones && full.movimientos && full.compartidos && full.voz_ia);

        let v1 = UserModules::v1_migrated_default();
        assert!(
            v1.inversiones
                && v1.movimientos
                && v1.presupuestos
                && v1.recurrentes
                && v1.rebalanceo
                && v1.voz_ia
        );
        assert!(!v1.compartidos && !v1.metas && !v1.pasivos && !v1.fiscalidad && !v1.fire);

        let json = serde_json::to_string(&v1).unwrap();
        let parsed: UserModules = serde_json::from_str(&json).unwrap();
        assert_eq!(parsed, v1);
    }

    #[test]
    fn asset_subtype_classification() {
        assert_eq!(
            AssetSubtype::classify_from_v1("crypto", "Bitcoin"),
            AssetSubtype::Cripto
        );
        assert_eq!(
            AssetSubtype::classify_from_v1("etf", "World ETF"),
            AssetSubtype::Etf
        );
        assert_eq!(
            AssetSubtype::classify_from_v1("cash", "Cuenta Remunerada"),
            AssetSubtype::CuentaRemunerada
        );
        assert_eq!(
            AssetSubtype::classify_from_v1("manual", "Hipoteca Casa"),
            AssetSubtype::PasivoDeuda
        );
    }
}
