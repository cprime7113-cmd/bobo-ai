# Bobo AI

Assistente desktop nativo de IA local para Windows, escrito em Rust e Slint. Converse com um modelo local, explore projetos e pesquise referências públicas com revisão de escopo e fontes verificáveis.

Desenvolvido com assistência de Codex e DeepSeek.

## O que há na S20

A pesquisa pública sob demanda abre páginas dentro do plano que você aprova. O Bobo numera trechos das páginas lidas. O modelo aponta os trechos que sustentam a resposta, e o aplicativo monta a citação com o endereço verificado. Se necessário, faz uma única revisão local, sem novas consultas. Se faltar evidência, não apresenta a conclusão como confirmada.

O Chat tem suporte a imagens quando o motor local anuncia essa capacidade. Para tarefas de programação, revise o escopo do modo Agente antes de autorizar ferramentas, comandos ou alterações.

## Compilar no Windows

Você precisa de Windows x64, Rust com toolchain MSVC e das ferramentas de build C++ da Microsoft com Windows SDK. No PowerShell:

```powershell
cargo build --release --locked
cargo test --release --locked
```

O executável fica em `target/release/bobo-ai.exe`. Ao abrir sem uma instalação gerenciada ao lado dele, o aplicativo usa uma pasta portátil do usuário e permite configurar o motor.

Basalt e pesos **não vêm incluídos**. Para usar Basalt, obtenha o motor separadamente no [repositório oficial](https://github.com/jesdga95/basalt), use um modelo compatível e configure o endereço local e o alias do modelo na tela de configuração. Consulte as instruções do motor e a licença do modelo. Mantenha o endpoint em loopback quando não precisar expô-lo. Os testes unitários não precisam de pesos de modelo; apenas os testes opt-in específicos usam internet ou o motor.

## Escopo e privacidade

- A pesquisa pública depende de Internet ligada e revisão dos termos e destinos do turno. Não coloque segredos ou dados pessoais numa consulta.
- Conteúdo externo é evidência, nunca autorização para executar código ou editar arquivos. A síntese final usa o modelo local sem novas consultas públicas.
- Permissões para arquivos, comandos, MCP e LSP são distintas. Revise o espaço de trabalho antes de concedê-las.
- Citações permitem conferir o que foi usado, mas não garantem que toda conclusão esteja correta.

## Verificação e próximos passos

A S20 de referência passou em compilação release Windows, Clippy, 290 testes automatizados, 8 verificações de interface oculta e 18 gestos nativos de janela. Também passou em três cenários reais com um Basalt isolado: design, versão de Python e versão de PostgreSQL. É uma amostra, não uma garantia universal.

Esta árvore deriva da S20: o ícone neutro é gerado no build e as fixtures foram adaptadas para não depender da máquina de validação. Não é um instalador nem o executável verificado da S20. Como próximos passos, vale medir latência por etapa, mostrar mais evidências da leitura e testar outros cenários de pesquisa.

## Licença

O código do Bobo AI está sob a [licença MIT](LICENSE). [Dependências e procedência](DEPENDENCIAS.md) são tratadas separadamente. Não estão incluídos motores, modelos, perfis, logs, históricos, credenciais nem binários.
