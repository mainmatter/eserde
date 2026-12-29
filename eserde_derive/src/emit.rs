use indexmap::IndexSet;
use quote::{format_ident, quote, ToTokens};
use syn::{parse::Parser, spanned::Spanned, Data, DeriveInput, GenericParam, Generics, Lifetime};

use crate::model::{PermissiveCompanionType, ShadowType};

impl ToTokens for ShadowType {
    fn to_tokens(&self, tokens: &mut proc_macro2::TokenStream) {
        let Self(input) = self;

        quote! {
            #[allow(dead_code)]
            #[derive(::eserde::_serde::Deserialize)]
            #[serde(crate = "eserde::_serde")]
            #input
        }
        .to_tokens(tokens);
    }
}

impl ToTokens for PermissiveCompanionType {
    fn to_tokens(&self, tokens: &mut proc_macro2::TokenStream) {
        let Self { ty_, impl_, .. } = self;
        quote! {
            #[derive(::eserde::_serde::Deserialize)]
            #[serde(crate = "eserde::_serde")]
            #ty_

            #impl_
        }
        .to_tokens(tokens);
    }
}

pub struct ImplDeserGenerics<'a> {
    deser_generics: Generics,
    input_generics: &'a Generics,
}

impl<'a> ImplDeserGenerics<'a> {
    pub fn new(
        input: &'a DeriveInput,
        eserde_aware_generics: &IndexSet<syn::Ident>,
    ) -> ImplDeserGenerics<'a> {
        let mut deser_generics = input.generics.clone();
        deser_generics.make_where_clause();
        if let Some(where_clause) = &mut deser_generics.where_clause {
            // Each type parameter must implement `Deserialize` for the
            // type to implement `Deserialize`.
            //
            // TODO: Take into account the `#[serde(bound)]` attribute https://serde.rs/container-attrs.html#bound
            for ty_param in input.generics.type_params() {
                let ident = &ty_param.ident;
                let predicate = if eserde_aware_generics.contains(ident) {
                    syn::parse_quote! { #ident: ::eserde::EDeserialize<'de> }
                } else {
                    syn::parse_quote! { #ident: ::eserde::_serde::Deserialize<'de> }
                };
                where_clause.predicates.push(predicate);
            }

            // Each lifetime parameter must be outlived by `'de`, the lifetime of the `Deserialize` trait.
            for lifetime_param in input.generics.lifetimes() {
                let lifetime = &lifetime_param.lifetime;
                where_clause
                    .predicates
                    .push(syn::parse_quote! { 'de: #lifetime });
            }
        } else {
            unreachable!()
        }

        // The `'de` lifetime of the `Deserialize` trait.
        // There is no way to add a lifetime to the `impl_generics` returned by `split_for_impl`, so we
        // have to create a new set of generics with the lifetime added and then split again.
        let param = GenericParam::Lifetime(syn::LifetimeParam::new(Lifetime::new(
            "'de",
            proc_macro2::Span::call_site(),
        )));
        deser_generics.params.push(param);

        Self {
            deser_generics,
            input_generics: &input.generics,
        }
    }

    pub fn split_for_impl(
        &self,
    ) -> (
        syn::ImplGenerics<'_>,
        syn::TypeGenerics<'_>,
        Option<&syn::WhereClause>,
    ) {
        let (impl_generics, _, where_clause) = self.deser_generics.split_for_impl();
        let (_, ty_generics, _) = self.input_generics.split_for_impl();
        (impl_generics, ty_generics, where_clause)
    }
}

/// Initialize the target type from the shadow type, assigning each field from the shadow type to the
/// corresponding field on the target type.
pub fn initialize_from_shadow(
    input: &Data,
    type_ident: &syn::Ident,
    shadow_binding: &syn::Ident,
    shadow_type_ident: &syn::Ident,
) -> proc_macro2::TokenStream {
    match input {
        Data::Struct(data) => {
            let fields = data.fields.members().map(|field| {
                quote! {
                    #field: #shadow_binding.#field
                }
            });
            quote! {
                #type_ident {
                    #(#fields),*
                }
            }
        }
        Data::Enum(e) => {
            let variants = e.variants.iter().map(|variant| {
                let variant_ident = &variant.ident;
                match &variant.fields {
                    syn::Fields::Named(fields) => {
                        let fields: Vec<_> = fields.named.iter().map(|field| {
                            let field = field.ident.as_ref().unwrap();
                            quote! {
                                #field
                            }
                        }).collect();
                        quote! {
                            #shadow_type_ident::#variant_ident { #(#fields),* } => #type_ident::#variant_ident { #(#fields),* }
                        }
                    }
                    syn::Fields::Unnamed(fields) => {
                        let fields: Vec<_> = fields.unnamed.iter().enumerate().map(|(i, _)| {
                            let i = format_ident!("__v{i}");
                            quote! {
                                #i
                            }
                        }).collect();
                        quote! {
                            #shadow_type_ident::#variant_ident(#(#fields),*) => #type_ident::#variant_ident(#(#fields),*)
                        }
                    }
                    syn::Fields::Unit => {
                        quote! {
                            #shadow_type_ident::#variant_ident => #type_ident::#variant_ident
                        }
                    }
                }
            });
            quote! {
                match #shadow_binding {
                    #(#variants),*
                }
            }
        }
        Data::Union(_) => unimplemented!(),
    }
}

/// Walk all fields on the companion types to report errors about missing values, if any.
pub fn collect_missing_errors(
    input: &DeriveInput,
    companion_type: &syn::Ident,
    companion_binding: &syn::Ident,
    n_errors: &syn::Ident,
) -> proc_macro2::TokenStream {
    match &input.data {
        Data::Struct(data) => {
            let rename_all = serde_rename_rule(&input.attrs, "rename_all");
            let accumulate = data.fields.iter().enumerate().filter_map(|(index, field)| {
                if serde_flag(&field.attrs, "skip")
                    || serde_flag(&field.attrs, "skip_deserializing")
                {
                    return None;
                }

                let field_member = field
                    .ident
                    .as_ref()
                    .map(|ident| quote!(#ident))
                    .unwrap_or_else(|| {
                        let index = syn::Index::from(index);
                        quote!(#index)
                    });
                let field_name = serde_field_name(field, index, rename_all);
                let path_suffix = field_path_suffix(field, index, &field_name);
                Some(quote! {
                    #companion_binding.#field_member.push_error_if_missing_at(
                        #field_name,
                        &[#(#path_suffix),*],
                    );
                })
            });
            quote! {
                #(#accumulate)*
                let __n_new_errors = ::eserde::reporter::ErrorReporter::n_errors();
                if __n_new_errors > #n_errors {
                    Err(())
                } else {
                    Ok(())
                }
            }
        }
        Data::Enum(e) => {
            let variant_rename_all = serde_rename_rule(&input.attrs, "rename_all");
            let field_rename_all = serde_rename_rule(&input.attrs, "rename_all_fields");
            let untagged = serde_flag(&input.attrs, "untagged");
            let content_name = serde_string_attribute(&input.attrs, "content");
            let variants = e.variants.iter().map(|variant| {
                let variant_ident = &variant.ident;

                if matches!(variant.fields, syn::Fields::Unit) {
                    return quote! {
                        #companion_type::#variant_ident => Ok(())
                    };
                }
                let bindings: Vec<_> = variant
                    .fields
                    .members()
                    .enumerate()
                    .map(|(i, _)| format_ident!("__v{}", i))
                    .collect();
                let destructure =
                    variant
                        .fields
                        .members()
                        .zip(bindings.iter())
                        .map(|(field, v)| {
                            quote! {
                                #field: #v
                            }
                        });
                let accumulate = variant
                    .fields
                    .iter()
                    .zip(bindings.iter())
                    .enumerate()
                    .filter_map(|(index, (field, v))| {
                        if serde_flag(&field.attrs, "skip")
                            || serde_flag(&field.attrs, "skip_deserializing")
                        {
                            return None;
                        }
                        let variant_name = serde_variant_name(variant, variant_rename_all);
                        let variant_prefix = if untagged {
                            Vec::new()
                        } else if let Some(content_name) = &content_name {
                            vec![
                                quote! { ::eserde::path::Segment::Map { key: #content_name.to_owned() } },
                                quote! { ::eserde::path::Segment::Enum { variant: #variant_name.to_owned() } },
                            ]
                        } else if serde_string_attribute(&input.attrs, "tag").is_some() {
                            Vec::new()
                        } else {
                            vec![quote! {
                                ::eserde::path::Segment::Enum { variant: #variant_name.to_owned() }
                            }]
                        };
                        let inherited_field_rule = serde_rename_rule(&variant.attrs, "rename_all")
                            .or(field_rename_all);
                        let field_name = serde_field_name(field, index, inherited_field_rule);
                        let mut path_suffix = variant_prefix;
                        path_suffix.extend(field_path_suffix(field, index, &field_name));
                        Some(quote! {
                            #v.push_error_if_missing_at(
                                #field_name,
                                &[#(#path_suffix),*],
                            );
                        })
                    });
                quote! {
                    #companion_type::#variant_ident { #(#destructure),* } => {
                        #(#accumulate)*
                        let __n_new_errors = ::eserde::reporter::ErrorReporter::n_errors();
                        if __n_new_errors > #n_errors {
                            Err(())
                        } else {
                            Ok(())
                        }
                    }
                }
            });
            quote! {
                match #companion_binding {
                    #(#variants),*
                }
            }
        }
        Data::Union(_) => unreachable!(),
    }
}

fn field_path_suffix(
    field: &syn::Field,
    index: usize,
    field_name: &str,
) -> Vec<proc_macro2::TokenStream> {
    if serde_flag(&field.attrs, "flatten") {
        // Flattened members do not have a key of their own in the input data.
        return Vec::new();
    }
    if field.ident.is_some() {
        let key = syn::LitStr::new(field_name, field.span());
        vec![quote! { ::eserde::path::Segment::Map { key: #key.to_owned() } }]
    } else {
        vec![quote! { ::eserde::path::Segment::Seq { index: #index } }]
    }
}

fn serde_field_name(field: &syn::Field, index: usize, rename_all: Option<RenameRule>) -> String {
    if let Some(ident) = &field.ident {
        let rust_name = ident.to_string().trim_start_matches("r#").to_owned();
        serde_string_attribute(&field.attrs, "rename").unwrap_or_else(|| {
            rename_all.map_or_else(|| rust_name.clone(), |rule| rule.field(&rust_name))
        })
    } else {
        index.to_string()
    }
}

fn serde_variant_name(variant: &syn::Variant, rename_all: Option<RenameRule>) -> String {
    let rust_name = variant
        .ident
        .to_string()
        .trim_start_matches("r#")
        .to_owned();
    serde_string_attribute(&variant.attrs, "rename").unwrap_or_else(|| {
        rename_all.map_or_else(|| rust_name.clone(), |rule| rule.variant(&rust_name))
    })
}

fn serde_flag(attrs: &[syn::Attribute], name: &str) -> bool {
    serde_metas(attrs).iter().any(|meta| {
        meta.path().is_ident(name) || (meta.path().is_ident("skip") && name == "skip_deserializing")
    })
}

fn serde_string_attribute(attrs: &[syn::Attribute], name: &str) -> Option<String> {
    serde_metas(attrs)
        .iter()
        .find(|meta| meta.path().is_ident(name))
        .and_then(|meta| directional_string(meta, "deserialize"))
}

fn serde_rename_rule(attrs: &[syn::Attribute], name: &str) -> Option<RenameRule> {
    serde_string_attribute(attrs, name).and_then(|rule| RenameRule::parse(&rule))
}

fn serde_metas(attrs: &[syn::Attribute]) -> Vec<syn::Meta> {
    attrs
        .iter()
        .filter(|attr| attr.path().is_ident("serde"))
        .filter_map(|attr| match &attr.meta {
            syn::Meta::List(list) => parse_meta_list(list.tokens.clone()),
            _ => None,
        })
        .flatten()
        .collect()
}

fn directional_string(meta: &syn::Meta, direction: &str) -> Option<String> {
    match meta {
        syn::Meta::NameValue(value) => string_literal(&value.value),
        syn::Meta::List(list) => parse_meta_list(list.tokens.clone())?
            .iter()
            .find(|nested| nested.path().is_ident(direction))
            .and_then(|nested| match nested {
                syn::Meta::NameValue(value) => string_literal(&value.value),
                _ => None,
            }),
        syn::Meta::Path(_) => None,
    }
}

fn parse_meta_list(tokens: proc_macro2::TokenStream) -> Option<Vec<syn::Meta>> {
    syn::punctuated::Punctuated::<syn::Meta, syn::Token![,]>::parse_terminated
        .parse2(tokens)
        .ok()
        .map(|metas| metas.into_iter().collect())
}

fn string_literal(expr: &syn::Expr) -> Option<String> {
    match expr {
        syn::Expr::Lit(syn::ExprLit {
            lit: syn::Lit::Str(value),
            ..
        }) => Some(value.value()),
        _ => None,
    }
}

#[derive(Clone, Copy)]
enum RenameRule {
    Lowercase,
    Uppercase,
    PascalCase,
    CamelCase,
    SnakeCase,
    ScreamingSnakeCase,
    KebabCase,
    ScreamingKebabCase,
}

impl RenameRule {
    fn parse(rule: &str) -> Option<Self> {
        Some(match rule {
            "lowercase" => Self::Lowercase,
            "UPPERCASE" => Self::Uppercase,
            "PascalCase" => Self::PascalCase,
            "camelCase" => Self::CamelCase,
            "snake_case" => Self::SnakeCase,
            "SCREAMING_SNAKE_CASE" => Self::ScreamingSnakeCase,
            "kebab-case" => Self::KebabCase,
            "SCREAMING-KEBAB-CASE" => Self::ScreamingKebabCase,
            // Serde's derive will also reject unknown rules. Treating it as no
            // rule here avoids adding a second, misleading diagnostic.
            _ => return None,
        })
    }

    fn field(self, name: &str) -> String {
        match self {
            Self::Lowercase | Self::SnakeCase => name.to_owned(),
            Self::Uppercase => name.to_ascii_uppercase(),
            Self::ScreamingSnakeCase => name.to_ascii_uppercase(),
            Self::PascalCase => {
                let mut output = String::new();
                let mut capitalize = true;
                for ch in name.chars() {
                    if ch == '_' {
                        capitalize = true;
                    } else if capitalize {
                        output.push(ch.to_ascii_uppercase());
                        capitalize = false;
                    } else {
                        output.push(ch);
                    }
                }
                output
            }
            Self::CamelCase => {
                let pascal = Self::PascalCase.field(name);
                pascal[..1].to_ascii_lowercase() + &pascal[1..]
            }
            Self::KebabCase => name.replace('_', "-"),
            Self::ScreamingKebabCase => name.to_ascii_uppercase().replace('_', "-"),
        }
    }

    fn variant(self, name: &str) -> String {
        match self {
            Self::Lowercase => name.to_ascii_lowercase(),
            Self::Uppercase => name.to_ascii_uppercase(),
            Self::ScreamingSnakeCase => Self::SnakeCase.variant(name).to_ascii_uppercase(),
            Self::PascalCase => name.to_owned(),
            Self::CamelCase => name[..1].to_ascii_lowercase() + &name[1..],
            Self::SnakeCase => {
                let mut output = String::new();
                for (index, ch) in name.char_indices() {
                    if index > 0 && ch.is_uppercase() {
                        output.push('_');
                    }
                    output.push(ch.to_ascii_lowercase());
                }
                output
            }
            Self::KebabCase => Self::SnakeCase.variant(name).replace('_', "-"),
            Self::ScreamingKebabCase => Self::ScreamingSnakeCase.variant(name).replace('_', "-"),
        }
    }
}
