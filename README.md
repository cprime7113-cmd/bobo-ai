# Gume

<img src="src/icons/gume-logo.svg" alt="Monograma do Gume" width="96">

Gume é o novo nome do Bobo AI. A pasta de dados legada não foi renomeada, para preservar perfis e históricos existentes.

Assistente desktop nativo de IA local para Windows, escrito em Rust e Slint. Converse com um modelo local, explore projetos e pesquise referências públicas com revisão de escopo e fontes verificáveis.

Desenvolvido com assistência de Codex e DeepSeek.

**Primeiro uso no Windows** · [Compilar](#compilar-no-windows) · [Conectar](#conectar-um-motor-local) · [Resolver problemas](docs/motores-locais.md) · [Privacidade](#escopo-e-privacidade)

Quer conhecer o app sem baixar um modelo? Compile o projeto, abra `target/release/gume.exe` e escolha **Usar sem motor**. Você pode explorar a interface e configurar a geração depois.

## Demonstração: da aprovação à fonte

![Interface da antiga S20: consulta aguardando aprovação, página aberta no painel e resposta com fonte](docs/demo/s20-demo-historica.gif)

*Gravação histórica da S20, anterior à identidade Gume. Cenário simulado na interface real, com dados de teste e sem chamadas de rede ou de modelo. Duração: 25 segundos.*

## O que há na S20

A pesquisa pública sob demanda abre páginas dentro do plano que você aprova. O Gume numera trechos das páginas lidas. O modelo aponta os trechos que sustentam a resposta, e o aplicativo monta a citação com o endereço verificado. Se necessário, faz uma única revisão local, sem novas consultas. Se faltar evidência, não apresenta a conclusão como confirmada.

O Chat tem suporte a imagens quando o motor local anuncia essa capacidade. Para tarefas de programação, revise o escopo do modo Agente antes de autorizar ferramentas, comandos ou alterações.

## Compilar no Windows

Em Windows x64, instale o [Rust com rustup](https://rust-lang.org/tools/install/) e as [ferramentas de build da Microsoft](https://learn.microsoft.com/cpp/overview/acquire-msvc), com a carga de trabalho **Desenvolvimento para desktop com C++**, o compilador MSVC e um Windows SDK. Abra um novo PowerShell e use Rust estável recente com o alvo `x86_64-pc-windows-msvc`. `rustc -vV` mostra o host ativo. A primeira compilação baixa dependências.

Com [Git para Windows](https://git-scm.com/downloads/win):

```powershell
git clone https://github.com/cprime7113-cmd/gume.git
Set-Location gume
cargo build --release --locked
cargo test --release --locked
```

Sem Git, baixe **Code > Download ZIP**, extraia e execute os comandos `cargo` na pasta que contém `Cargo.toml`. O executável fica em `target/release/gume.exe`. O build e a suíte padrão não precisam de Basalt, pesos ou GPU. Alguns testes opt-in exigem rede ou um motor local.

## Conectar um motor local

O projeto não inclui Basalt nem pesos. Se você instalou o Basalt separadamente, siga o [guia oficial do motor](https://github.com/jesdga95/basalt#quick-start) e confirme os requisitos de hardware antes de baixar um modelo. O [pacote Qwen4 NVFP4 usado no exemplo do Basalt](https://huggingface.co/jesdga/Qwen4-35B-A3B-Basalt) tem cerca de 34,4 GB em disco e licença própria; esse tamanho não é um requisito de VRAM.

1. Inicie o servidor em loopback, conforme o guia do motor. No exemplo oficial, a porta é `8080` e o alias é `qwen4`. Confira se `http://127.0.0.1:8080/health` responde.
2. Abra `target/release/gume.exe` e selecione **Endpoint OpenAI local** na primeira abertura ou em **Motor local**. No exemplo, use `http://127.0.0.1:8080/v1` e o alias `qwen4`. Ajuste a porta e o alias se forem diferentes. Informe só a URL base que termina em `/v1`.
3. Clique em **Testar conexão** e, se estiver tudo certo, em **Salvar motor**. Você também pode escolher **Usar sem motor** e configurar depois.

**Basalt (Gerenciado)** é para instalações com o layout que o Gume reconhece, não para um servidor instalado separadamente. Sem um layout gerenciado reconhecido, o Gume usa `%LOCALAPPDATA%\BoboAI` quando esse diretório está disponível.

### Meu servidor já está rodando. O que preencho?

| Perfil | Endereço inicial no Gume | Modelo |
|---|---|---|
| llama.cpp server | `http://127.0.0.1:8080/v1` | ID anunciado pelo servidor |
| Ollama | `http://127.0.0.1:11434/v1` | ID local completo, incluindo a tag |
| LM Studio | `http://127.0.0.1:1234/v1` | ID do modelo servido |
| OpenAI local personalizado | `http://127.0.0.1:<porta>/v1` | ID retornado por `/v1/models` |

As portas são sugestões do aplicativo. Se o servidor usa outra porta, ajuste o endereço. Para verificar a configuração, envie uma pergunta curta e confira a resposta. O teste de conexão verifica o catálogo do servidor. A geração, o uso de ferramentas e a visão têm requisitos próprios.

Se aparecer **ID não listado**, confira o identificador completo, inclusive letras maiúsculas e minúsculas. O [guia de diagnóstico](docs/motores-locais.md) explica como conferir o catálogo e testar o botão **Parar**.

## Escopo e privacidade

- A pesquisa pública depende de Internet ligada e revisão dos termos e destinos do turno. Não coloque segredos ou dados pessoais numa consulta.
- Conteúdo externo é evidência, nunca autorização para executar código ou editar arquivos. A síntese final usa o modelo local sem novas consultas públicas.
- Permissões para arquivos, comandos, MCP e LSP são distintas. Revise o espaço de trabalho antes de concedê-las.
- Citações permitem conferir o que foi usado, mas não garantem que toda conclusão esteja correta.

## Verificação e próximos passos

A S20 de referência passou em compilação release Windows, Clippy, 290 testes automatizados, 8 verificações de interface oculta e 18 gestos nativos de janela. Também passou em três cenários reais com um Basalt isolado: design, versão de Python e versão de PostgreSQL. É uma amostra, não uma garantia universal.

Esta árvore deriva da S20: o Gume usa a mesma identidade visual na interface e nos recursos do Windows; as fixtures foram adaptadas para não depender da máquina de validação. Não é um instalador nem o executável verificado da S20. Como próximos passos, vale medir latência por etapa, mostrar mais evidências da leitura e testar outros cenários de pesquisa.

**Referência histórica de compilação:** a versão pública anterior foi compilada e testado em um Windows x64 com cache vazio e a toolchain MSVC já instalada. A [verificação em um Windows novo do GitHub Actions](https://github.com/cprime7113-cmd/gume/actions/runs/50697603716) é separada do teste local e não usa GPU nem modelo.

## Licença

O código do Gume está sob a [licença MIT](LICENSE). [Dependências e procedência](DEPENDENCIAS.md) são tratadas separadamente. Não estão incluídos motores, modelos, perfis, logs, históricos, credenciais nem binários.
