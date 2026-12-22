# Dependências e procedência

- **Gume:** código e documentação próprios desta árvore sob a licença MIT. A lista de dependências está em `Cargo.toml` e `Cargo.lock`; os pacotes externos não são vendorizados aqui.
- **Slint 1.19.1:** interface do aplicativo. Consulte as [opções oficiais de licença](https://www.slint.dev/legal/) e os avisos da versão usada, especialmente antes de distribuir binários. Os termos do Slint são independentes da licença do Gume.
- **Basalt:** motor separado, por Jesus Gulfo e colaboradores. O [projeto upstream](https://github.com/jesdga95/basalt) fornece sua [licença MIT](https://github.com/jesdga95/basalt/blob/main/LICENSE) e [avisos próprios de terceiros](https://github.com/jesdga95/basalt/blob/main/THIRD_PARTY_LICENSES). Nem o código nem o executável desse motor são redistribuídos aqui.
- **Modelos:** arquivos não incluídos. Cada versão, adaptação e formato de pesos tem seus próprios avisos e termos. Consulte a documentação do fornecedor antes de usar ou distribuir.
- **Identidade visual:** o monograma do Gume faz parte do projeto em SVG e ICO. A arte antiga não integra os recursos do executável.
- **Inspeção de código** · A pasta [inspect](inspect/Cargo.toml) contém o módulo Rust do Gume. O Cargo resolve Tree-sitter e as gramáticas de Rust, Python, JavaScript e TypeScript. Confira os manifestos e arquivos de bloqueio para conhecer as versões.
