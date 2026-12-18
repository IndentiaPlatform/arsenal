//! Typed projections for the registry's relational view of IndentiaDB.
use proc_macro::TokenStream;
use quote::quote;
use syn::{
    parse_macro_input, punctuated::Punctuated, Attribute, Data, DeriveInput, Expr, LitStr, Token,
};
fn attr(attrs: &[Attribute], key: &str) -> Option<String> {
    let mut res = None;
    for a in attrs.iter().filter(|a| a.path().is_ident("store")) {
        a.parse_nested_meta(|m| {
            let v = if m.input.peek(Token![=]) {
                m.value()?.parse::<LitStr>()?.value()
            } else {
                String::new()
            };
            if m.path.is_ident(key) {
                res = Some(v)
            }
            Ok(())
        })
        .expect("store attribute");
    }
    res
}
#[proc_macro_derive(FromRow, attributes(store))]
pub fn derive_row(input: TokenStream) -> TokenStream {
    let d = parse_macro_input!(input as DeriveInput);
    let name = d.ident;
    let Data::Struct(body) = d.data else {
        panic!("expected a struct")
    };
    let fields=body.fields.iter().map(|f|{
        let id=f.ident.as_ref().unwrap();
        let k=attr(&f.attrs,"rename").unwrap_or_else(||id.to_string().trim_start_matches("r#").to_owned());
        let value=if attr(&f.attrs,"skip").is_some(){
            quote!(Default::default())
        }else if attr(&f.attrs,"flatten").is_some(){
            quote!(::arsenal_store::FromRow::from_row(row)?)
        }else if attr(&f.attrs,"default").is_some(){
            quote!(if row.contains(#k){::arsenal_store::Row::try_get(row,#k)?}else{Default::default()})
        }else if attr(&f.attrs,"try_from").is_some(){
            quote!(::arsenal_store::Row::try_get::<String,_>(row,#k)?.try_into().map_err(|_|::arsenal_store::Error::invalid(#k))?)
        }else{quote!(::arsenal_store::Row::try_get(row,#k)?)};
        quote!(#id:#value)
    });
    quote! {
        impl<'r> ::arsenal_store::FromRow<'r,::arsenal_store::Record> for #name{
            fn from_row(row:&'r ::arsenal_store::Record)->::arsenal_store::Result<Self>{
                Ok(Self{#(#fields,)*})
            }
        }
    }
    .into()
}
#[proc_macro_derive(Type, attributes(store))]
pub fn derive_type(input: TokenStream) -> TokenStream {
    let d = parse_macro_input!(input as DeriveInput);
    let snake = attr(&d.attrs, "rename_all").as_deref() == Some("snake_case");
    let name = d.ident;
    let Data::Enum(body) = d.data else {
        panic!("expected an enum")
    };
    let ids: Vec<_> = body.variants.iter().map(|v| &v.ident).collect();
    let vals: Vec<_> = body
        .variants
        .iter()
        .map(|v| {
            attr(&v.attrs, "rename").unwrap_or_else(|| {
                let mut s = String::new();
                for c in v.ident.to_string().chars() {
                    if snake && c.is_uppercase() && !s.is_empty() {
                        s.push('_')
                    }
                    s.push(c.to_ascii_lowercase())
                }
                s
            })
        })
        .collect();
    quote! {
        impl ::arsenal_store::Encode for #name{
            fn encode(&self)->::arsenal_store::Cell{
                ::arsenal_store::Cell::Text(match self{#(Self::#ids=>#vals,)*}.to_owned())
            }
        }
        impl ::arsenal_store::Decode for #name{
            fn decode(v:&::arsenal_store::Cell)->::arsenal_store::Result<Self>{
                match <String as ::arsenal_store::Decode>::decode(v)?.as_str(){
                    #(#vals=>Ok(Self::#ids),)*
                    _=>Err(::arsenal_store::Error::invalid(stringify!(#name)))
                }
            }
        }
    }
    .into()
}
type Columns = std::collections::BTreeMap<String, Vec<(String, String)>>;
fn checked(input: TokenStream, mode: &str) -> TokenStream {
    static MAP: std::sync::OnceLock<Columns> = std::sync::OnceLock::new();
    let map = MAP.get_or_init(|| serde_json::from_str(include_str!("../columns.json")).unwrap());
    let args = parse_macro_input!(input with Punctuated::<Expr,Token![,]>::parse_terminated);
    let mut it = args.iter();
    let target = (mode == "as").then(|| it.next().unwrap());
    let sql = it.next().unwrap();
    let query: syn::LitStr = syn::parse2(quote!(#sql)).expect("query literal");
    let binds = it.map(|e| {
        if let Expr::Cast(c) = e {
            let arg = if quote!(#c).to_string().ends_with(" as i64") {
                e
            } else {
                c.expr.as_ref()
            };
            quote!(.bind(&(#arg)))
        } else {
            quote!(.bind(&(#e)))
        }
    });
    let Some(cols) = map.get(&query.value()) else {
        if mode != "query" {
            return syn::Error::new(query.span(), "missing result signature")
                .to_compile_error()
                .into();
        }
        return quote!(::arsenal_store::query(#query)#(#binds)*).into();
    };
    let names: Vec<_> = cols
        .iter()
        .map(|(n, _)| syn::Ident::new_raw(n, query.span()))
        .collect();
    let types: Vec<_> = cols
        .iter()
        .map(|(_, ty)| syn::parse_str::<syn::Type>(ty).unwrap())
        .collect();
    let idx: Vec<_> = (0..cols.len()).collect();
    if mode == "scalar" {
        let ty = &types[0];
        return quote!(::arsenal_store::query_scalar::<::arsenal_store::Graph,#ty>(#query)#(#binds)*).into();
    }
    if let Some(t) = target {
        return quote!(::arsenal_store::project(#query, |row|Ok(#t{#(#names: ::arsenal_store::Row::try_get(row,#idx)?,)*}))#(#binds)*).into();
    }
    quote!({
        #[derive(Debug,Clone)]
        struct Projection {#(#names: #types,)*}
        ::arsenal_store::project(#query,|row|Ok(Projection{#(#names: ::arsenal_store::Row::try_get(row,#idx)?,)*}))#(#binds)*
    }).into()
}
#[proc_macro]
pub fn query(i: TokenStream) -> TokenStream {
    checked(i, "query")
}
#[proc_macro]
pub fn query_as(i: TokenStream) -> TokenStream {
    checked(i, "as")
}
#[proc_macro]
pub fn query_scalar(i: TokenStream) -> TokenStream {
    checked(i, "scalar")
}
