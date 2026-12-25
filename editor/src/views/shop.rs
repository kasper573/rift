//! A shop's page.

use engine::systems::shop::{ShopBuys, ShopDef};
use engine::{field_name, field_names};

use crate::forms::PageTerms;

pub(crate) fn terms_of() -> PageTerms {
    let mut terms = PageTerms {
        first: field_names!(ShopDef, name, sells),
        tucked: field_names!(ShopDef, buys_back, mark),
        ..PageTerms::default()
    };
    let by_place = "what each player has left to buy goes by a ware's place, \
                    so those after it now count another's";
    terms
        .reordered
        .insert(field_name!(ShopDef, sells), by_place);
    terms.either.insert(
        field_name!(ShopDef, buys),
        (field_name!(ShopBuys, item), field_name!(ShopBuys, sort)),
    );
    terms
}
