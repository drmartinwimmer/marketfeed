# Changelog

## [0.2.2](https://github.com/drmartinwimmer/marketfeed/compare/marketfeed-v0.2.1...marketfeed-v0.2.2) (2027-01-02)


### Features

* annotate workspace configuration structs with api-manifest ConfigFile ([4b4df70](https://github.com/drmartinwimmer/marketfeed/commit/4b4df70b9500866eaa57661c3180fa3fcd871b59))
* annotate workspace configuration structs with api-manifest ConfigFile ([5b37a21](https://github.com/drmartinwimmer/marketfeed/commit/5b37a219ae371ad995d67914f35b7fa7e516635c))

## [0.2.1](https://github.com/drmartinwimmer/marketfeed/compare/marketfeed-v0.2.0...marketfeed-v0.2.1) (2026-12-27)


### Features

* **cache:** implement marketfeed-cache crate ([85026a4](https://github.com/drmartinwimmer/marketfeed/commit/85026a4e4c85ea5168616a0d35e960c901556439))
* **cache:** implement marketfeed-cache crate ([485b2bd](https://github.com/drmartinwimmer/marketfeed/commit/485b2bd33d529de16bee7921426a808cb859d35b))


### Bug Fixes

* **marketfeed:** enable arbitrary-precision JSON deserialization for Decimal ([32eafad](https://github.com/drmartinwimmer/marketfeed/commit/32eafaddb2112e65dd241da7107a7a272529e11a))
* **marketfeed:** enable arbitrary-precision JSON deserialization for Decimal ([aa03c38](https://github.com/drmartinwimmer/marketfeed/commit/aa03c381a3d9c82e51a971d1db2c26272a20c76e))

## [0.2.0](https://github.com/drmartinwimmer/marketfeed/compare/marketfeed-v0.1.0...marketfeed-v0.2.0) (2026-11-17)


### Features

* add CLI subcommands, credential config, and documentation ([788fe61](https://github.com/drmartinwimmer/marketfeed/commit/788fe61b67f8bfab0b17dbb8e68f5caf43e68492))
* add Marketstack, CoinMarketCap, and OpenExchangeRates REST clients ([ea9559a](https://github.com/drmartinwimmer/marketfeed/commit/ea9559a8d4a3b6d85daf2fa7dbc7f406880a417d))
* add Marketstack, CoinMarketCap, and OpenExchangeRates REST clients ([9cb16ff](https://github.com/drmartinwimmer/marketfeed/commit/9cb16ff8c19ac10985bc13682b4a95d45b1af8b7))
* add shared pagination types and core dependencies ([c871df7](https://github.com/drmartinwimmer/marketfeed/commit/c871df7f810bf8dfdd2f6a54f3217a60cf8d99ce))
* add shared pagination types and core dependencies ([0111cfb](https://github.com/drmartinwimmer/marketfeed/commit/0111cfb5cc87822e20dbc0e6eab3a4144d2a26a2))
* add Xetra and Investing.com CSV readers ([813cd43](https://github.com/drmartinwimmer/marketfeed/commit/813cd43faaf1185fd99fc6f0d2d6460096279b3f))
* add Xetra and Investing.com CSV readers ([9f278c6](https://github.com/drmartinwimmer/marketfeed/commit/9f278c69c91c7a74d0cc3ff2e495c5c782b12901))
* **cli:** implement CLI subcommands, secrets loading, and documentation (Milestone 4) ([2a69dfc](https://github.com/drmartinwimmer/marketfeed/commit/2a69dfc490e87bff88de3ba1e2648c542cf6b47b))
* **cli:** load secrets lazily, add --secrets-file, and sync plan docs ([22b924f](https://github.com/drmartinwimmer/marketfeed/commit/22b924f8e8a9644703ea603fedddad9660d61ab9))
* **cli:** load secrets lazily, add --secrets-file, and sync plan docs ([d530c99](https://github.com/drmartinwimmer/marketfeed/commit/d530c997c98926ec84c14ea8d9ef1ce038e99c67))
* **cli:** move CLI commands to binary and gate clap behind cli feature ([60477ad](https://github.com/drmartinwimmer/marketfeed/commit/60477adddceb36b0d833b348eb384ae72313497d))
* derive PartialOrd and Ord on entry and rates structs ([8dc12c0](https://github.com/drmartinwimmer/marketfeed/commit/8dc12c0ff66d3fdbec5315ec77bd4033beda56d9))
* initialize marketfeed library and CLI crate ([b4fa873](https://github.com/drmartinwimmer/marketfeed/commit/b4fa8730bac7c0e53f69d7c48c70ece3c6d519ad))
* initialize marketfeed library and CLI crate ([4c43c23](https://github.com/drmartinwimmer/marketfeed/commit/4c43c23a1f912cc5928f808519e1d0312f8ea79e))
* isolate CLI commands to binary and derive Ord on entry structs ([79ba257](https://github.com/drmartinwimmer/marketfeed/commit/79ba257c594140d5f17f2648eef20268a138fd90))
* make Marketstack PageLimit::All safety ceiling configurable ([8a42865](https://github.com/drmartinwimmer/marketfeed/commit/8a4286595a19e0f3de87b46d9ff15a9801c0ccdf))
* make Marketstack PageLimit::All safety ceiling configurable ([cfca619](https://github.com/drmartinwimmer/marketfeed/commit/cfca61985c4890a2e833a7780be89dc789739105))
* **secrets:** support custom config search path with default fallback ([3a8974a](https://github.com/drmartinwimmer/marketfeed/commit/3a8974a9b6e552d877bb98649ee9d0ee74e54e3e))


### Bug Fixes

* gate test-only with_base_url constructors behind #[cfg(test)] ([00b21b9](https://github.com/drmartinwimmer/marketfeed/commit/00b21b9dd1d52040e8a9a5b51c5c477b20f8a51f))
* gate test-only with_base_url constructors behind #[cfg(test)] ([c2e8bc8](https://github.com/drmartinwimmer/marketfeed/commit/c2e8bc8f70fc3738e5e3ff742d1131de764be5fa))
* **marketstack:** make EOD OHLCV fields optional and serialize Z timestamps ([8062fb7](https://github.com/drmartinwimmer/marketfeed/commit/8062fb7f6d11d63bd06585d9452c0a7a61744b1a))
* **marketstack:** make EOD OHLCV fields optional and serialize Z timestamps ([d96af65](https://github.com/drmartinwimmer/marketfeed/commit/d96af6528fdd38ecee0547f370e5a400191c487f))
* reject empty or whitespace API credentials in online clients ([e9e5924](https://github.com/drmartinwimmer/marketfeed/commit/e9e59247eeb4b7b3ad09b59cc208b171c5d7ca64))
* reject empty or whitespace API credentials in online clients ([a983a9e](https://github.com/drmartinwimmer/marketfeed/commit/a983a9ef2d28495a1dc52ca028e01ab9cfd602c6))
* **xetra:** recognize quoted Xetra CSV preamble lines ([33fc8ae](https://github.com/drmartinwimmer/marketfeed/commit/33fc8ae80cc1905edf7634fb294553b8fb6374ca))
* **xetra:** recognize quoted Xetra CSV preamble lines ([6052d9b](https://github.com/drmartinwimmer/marketfeed/commit/6052d9b38e644467a503c62fa3f55c17a42c9825))
