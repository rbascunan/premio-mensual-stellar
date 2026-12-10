#![cfg(test)]

use super::{dia_10_del_mes_siguiente, Error, PremioMensual, PremioMensualClient};
use soroban_sdk::{
    testutils::{Address as _, Events, Ledger},
    token::{StellarAssetClient, TokenClient},
    Address, Env,
};

const PERIODO: u32 = 202610; // octubre 2026
const PREMIO: i128 = 50_0000000; // 50 unidades con 7 decimales, como USDC en Stellar

// 10 de noviembre de 2026, 00:00 UTC
const DIA_10_NOV_2026: u64 = 1_794_268_800;

struct Escenario<'a> {
    env: Env,
    premio: PremioMensualClient<'a>,
    token: TokenClient<'a>,
    usdc: StellarAssetClient<'a>,
}

fn preparar() -> Escenario<'static> {
    let env = Env::default();
    env.mock_all_auths();

    let admin = Address::generate(&env);
    let emisor = Address::generate(&env);
    let usdc = env.register_stellar_asset_contract_v2(emisor);
    let token_id = usdc.address();

    let contrato_id = env.register(PremioMensual, ());
    let premio = PremioMensualClient::new(&env, &contrato_id);
    premio.iniciar(&admin, &token_id, &PREMIO);

    // La comunidad fondea el contrato con 3 meses de premios.
    StellarAssetClient::new(&env, &token_id).mint(&contrato_id, &(PREMIO * 3));

    let token = TokenClient::new(&env, &token_id);
    let usdc = StellarAssetClient::new(&env, &token_id);
    Escenario { env, premio, token, usdc }
}

/// Crea un patrocinador con 100 USDC y le hace autorizar `autorizado` al contrato.
fn patrocinador_con_approve(e: &Escenario, autorizado: i128) -> Address {
    let patrocinador = Address::generate(&e.env);
    e.usdc.mint(&patrocinador, &(PREMIO * 2));
    if autorizado > 0 {
        let vence = e.env.ledger().sequence() + 1_000;
        e.token.approve(&patrocinador, &e.premio.address, &autorizado, &vence);
    }
    patrocinador
}

#[test]
fn fondea_la_bolsa_con_approve_y_transfer_from() {
    let e = preparar();
    let patrocinador = patrocinador_con_approve(&e, PREMIO);
    let saldo_antes = e.premio.saldo();

    e.premio.fondear(&patrocinador, &PREMIO);

    assert_eq!(e.premio.saldo(), saldo_antes + PREMIO);
    assert_eq!(e.token.balance(&patrocinador), PREMIO);
    // El approve se consumió completo: no puede cobrar otra vez.
    assert_eq!(e.token.allowance(&patrocinador, &e.premio.address), 0);
}

#[test]
fn no_se_puede_fondear_sin_approve() {
    let e = preparar();
    let patrocinador = patrocinador_con_approve(&e, 0);
    let saldo_antes = e.premio.saldo();

    assert!(e.premio.try_fondear(&patrocinador, &PREMIO).is_err());
    assert_eq!(e.premio.saldo(), saldo_antes);
    assert_eq!(e.token.balance(&patrocinador), PREMIO * 2);
}

#[test]
fn un_extrano_no_puede_fondear_en_nombre_de_otro() {
    let e = preparar();
    let patrocinador = patrocinador_con_approve(&e, PREMIO);
    let saldo_antes = e.premio.saldo();

    // A partir de acá nadie firma: el patrocinador no autorizó esta llamada.
    e.env.set_auths(&[]);
    assert!(e.premio.try_fondear(&patrocinador, &PREMIO).is_err());

    assert_eq!(e.premio.saldo(), saldo_antes);
    assert_eq!(e.token.balance(&patrocinador), PREMIO * 2);
}

#[test]
fn un_extrano_no_puede_aprobar_el_pago() {
    let e = preparar();
    let ana = Address::generate(&e.env);
    e.premio.cargar_puntos(&PERIODO, &ana, &500);

    // Sin la firma de la administradora no se puede liberar el premio.
    e.env.set_auths(&[]);
    assert!(e.premio.try_aprobar(&PERIODO).is_err());

    e.env.ledger().set_timestamp(DIA_10_NOV_2026);
    assert_eq!(e.premio.try_pagar(&PERIODO), Err(Ok(Error::NoAprobado)));
    assert_eq!(e.token.balance(&ana), 0);
}

#[test]
fn calcula_el_dia_10_del_mes_siguiente() {
    assert_eq!(dia_10_del_mes_siguiente(PERIODO), Ok(DIA_10_NOV_2026));
    // Diciembre pasa al 10 de enero del año siguiente.
    assert_eq!(dia_10_del_mes_siguiente(202612), Ok(1_799_539_200));
    assert_eq!(dia_10_del_mes_siguiente(202613), Err(Error::PeriodoInvalido));
}

#[test]
fn gana_el_de_mas_puntos_y_cobra_el_premio() {
    let e = preparar();
    let ana = Address::generate(&e.env);
    let luis = Address::generate(&e.env);
    let sofia = Address::generate(&e.env);

    e.premio.cargar_puntos(&PERIODO, &ana, &900);
    e.premio.cargar_puntos(&PERIODO, &luis, &1_240);
    e.premio.cargar_puntos(&PERIODO, &sofia, &300);
    e.premio.aprobar(&PERIODO);

    e.env.ledger().set_timestamp(DIA_10_NOV_2026);
    let ganador = e.premio.pagar(&PERIODO);

    assert_eq!(ganador, luis);
    assert_eq!(e.token.balance(&luis), PREMIO);
    assert_eq!(e.token.balance(&ana), 0);

    let estado = e.premio.consultar(&PERIODO).unwrap();
    assert!(estado.pagado);
    assert_eq!(estado.puntos_ganador, 1_240);
}

#[test]
fn emite_eventos_al_cargar_aprobar_y_pagar() {
    let e = preparar();
    let ana = Address::generate(&e.env);

    e.premio.cargar_puntos(&PERIODO, &ana, &500);
    assert_eq!(e.env.events().all().events().len(), 1);

    e.premio.aprobar(&PERIODO);
    assert_eq!(e.env.events().all().events().len(), 1);

    e.env.ledger().set_timestamp(DIA_10_NOV_2026);
    e.premio.pagar(&PERIODO);
    // El pago emite el evento de transferencia del token y el PremioPagado del contrato.
    assert_eq!(e.env.events().all().events().len(), 2);
}

#[test]
fn no_paga_sin_aprobacion_de_la_administradora() {
    let e = preparar();
    let ana = Address::generate(&e.env);
    e.premio.cargar_puntos(&PERIODO, &ana, &500);

    e.env.ledger().set_timestamp(DIA_10_NOV_2026);
    assert_eq!(e.premio.try_pagar(&PERIODO), Err(Ok(Error::NoAprobado)));
    assert_eq!(e.token.balance(&ana), 0);
}

#[test]
fn no_paga_antes_del_dia_10() {
    let e = preparar();
    let ana = Address::generate(&e.env);
    e.premio.cargar_puntos(&PERIODO, &ana, &500);
    e.premio.aprobar(&PERIODO);

    e.env.ledger().set_timestamp(DIA_10_NOV_2026 - 1); // 9 de noviembre, 23:59:59
    assert_eq!(e.premio.try_pagar(&PERIODO), Err(Ok(Error::AntesDelDia10)));

    e.env.ledger().set_timestamp(DIA_10_NOV_2026);
    assert_eq!(e.premio.pagar(&PERIODO), ana);
}

#[test]
fn no_paga_dos_veces_el_mismo_mes() {
    let e = preparar();
    let ana = Address::generate(&e.env);
    e.premio.cargar_puntos(&PERIODO, &ana, &500);
    e.premio.aprobar(&PERIODO);
    e.env.ledger().set_timestamp(DIA_10_NOV_2026);

    e.premio.pagar(&PERIODO);
    assert_eq!(e.premio.try_pagar(&PERIODO), Err(Ok(Error::YaPagado)));
    assert_eq!(e.token.balance(&ana), PREMIO);
}

#[test]
fn en_empate_gana_el_primero_en_llegar() {
    let e = preparar();
    let ana = Address::generate(&e.env);
    let luis = Address::generate(&e.env);

    e.premio.cargar_puntos(&PERIODO, &ana, &800);
    e.premio.cargar_puntos(&PERIODO, &luis, &800);

    assert_eq!(e.premio.consultar(&PERIODO).unwrap().ganador, Some(ana));
}

#[test]
fn no_se_puede_cargar_dos_veces_ni_despues_de_aprobar() {
    let e = preparar();
    let ana = Address::generate(&e.env);
    let luis = Address::generate(&e.env);

    e.premio.cargar_puntos(&PERIODO, &ana, &500);
    assert_eq!(
        e.premio.try_cargar_puntos(&PERIODO, &ana, &5_000),
        Err(Ok(Error::EmbajadorYaCargado))
    );

    e.premio.aprobar(&PERIODO);
    assert_eq!(
        e.premio.try_cargar_puntos(&PERIODO, &luis, &5_000),
        Err(Ok(Error::PeriodoYaAprobado))
    );
}

#[test]
fn solo_la_administradora_puede_cargar_puntos() {
    let env = Env::default();
    let admin = Address::generate(&env);
    let token_id = env.register_stellar_asset_contract_v2(Address::generate(&env)).address();
    let contrato_id = env.register(PremioMensual, ());
    let premio = PremioMensualClient::new(&env, &contrato_id);
    premio.iniciar(&admin, &token_id, &PREMIO);

    // Sin la firma de la administradora, la llamada se rechaza.
    let intruso = Address::generate(&env);
    assert!(premio.try_cargar_puntos(&PERIODO, &intruso, &10_000).is_err());
}
