# Conectar um motor local no Windows

Comece com um pedido curto. Isso ajuda a distinguir problemas de conexão, de geração e de desempenho antes de enviar uma conversa longa ou abrir um projeto.

## 1. Confira o servidor

Inicie o servidor do seu modelo no computador. Para um servidor que você administra separadamente, use um dos [perfis locais](../README.md#meu-servidor-já-está-rodando-o-que-preencho). Reserve o modo **Basalt (Gerenciado)** para o layout de instalação reconhecido pelo aplicativo.

Para conferir os nomes anunciados por um servidor compatível, ajuste a porta e execute no PowerShell.

```powershell
$base = 'http://127.0.0.1:8080/v1'
$catalogo = Invoke-RestMethod -Uri "$base/models" -TimeoutSec 5 -MaximumRedirection 0
$catalogo.data | Select-Object -ExpandProperty id
```

Esse comando consulta o catálogo. Não envia conversa nem pede geração. O Gume aceita HTTP local em `127.0.0.1` ou `localhost`, com porta explícita. Não coloque senha, token ou chave no endereço. Um servidor local pode repassar dados a outro serviço. Confira a configuração do motor antes de usar dados privados.

## 2. Selecione e confirme o modelo

1. Em **Motor local**, confira o perfil, a porta e o ID. Use a URL base terminada em `/v1`. O Gume acrescenta a rota da operação.
2. Clique em **Testar conexão**. Se o campo do modelo estava vazio, confira se a sugestão é o ID desejado. Copie o ID completo, incluindo sufixos como `:latest` quando presentes.
3. Informe o contexto realmente configurado no servidor. Em perfis compatíveis, o valor inicial é 32.768 tokens, com intervalo aceito de 1.024 a 262.144. Esse campo não aumenta a capacidade do motor.
4. Clique em **Salvar motor**. No Chat, com a pesquisa desligada, envie “Responda somente com o resultado de 6 × 7”. Confira se a resposta termina corretamente.

## 3. Identifique o problema

| O que acontece | O que conferir |
|---|---|
| Conexão não confirmada | Confira a porta, o servidor e a rota. O Gume não segue redirecionamentos nem envia credenciais ao consultar o catálogo. |
| Sem modelos | Verifique se o servidor anuncia modelos locais aceitos em `data[].id`. A lista é filtrada e limitada. |
| ID não listado | O catálogo trouxe outros IDs. Confira maiúsculas, tag e perfil. O cliente examina até 512 entradas e conserva até 64 IDs únicos aceitos. |
| Conectado, mas sem resposta | Confira o suporte do servidor a `POST /v1/chat/completions` com streaming. O modelo pode precisar de tempo para carregar mesmo que apareça no catálogo. |
| Conversas curtas funcionam e as longas falham | Compare o limite do motor com o tamanho da entrada, das ferramentas e da saída reservada. Reduza o histórico em uma conversa de teste. |
| Chat funciona e Agente falha | Confira o suporte do modelo e do template a chamadas de ferramentas. Teste com um projeto descartável. |

O catálogo de um motor compatível não garante que o modelo já esteja na memória. A visão no Gume exige o Basalt gerenciado com o recurso ativo.

## 4. Teste a interrupção

Peça uma resposta longa e clique em **Parar** após o primeiro trecho. Envie uma nova pergunta curta. Confira se o Chat volta a responder sem incorporar o texto interrompido. O tempo para o motor liberar os recursos depende da implementação do servidor.

Para verificar as regressões de rede local e de seleção de modelo no código, execute na pasta do repositório.

```powershell
cargo test --release --locked stop_before_registration_rejects_late_socket
cargo test --release --locked full_chat_turn_stops_after_visible_loopback_chunk
cargo test --release --locked compatible_health_requires_the_selected_id
```

Os testes usam servidores temporários de loopback. Para relatar uma falha, informe o commit, a versão do Windows e do motor, o perfil, o resultado esperado e passos com dados fictícios. Remova conversas, caminhos pessoais, identificadores privados, credenciais e endereços internos.

## 5. Diferencie a entrega incremental de uma resposta apenas rápida

Na raiz de uma cópia limpa do código, rode:

```powershell
cargo test --release --locked compatible_local_chat_uses_configured_model_and_never_echoes_http_error_body
```

Confira que **um teste foi executado e passou**. O servidor da fixture usa uma porta de loopback temporária e envia o primeiro trecho junto aos cabeçalhos. Ele só libera o restante da resposta depois que o Chat publica um evento com o prefixo esperado. O cliente precisa então devolver a resposta final completa. Isso verifica a ordem dos eventos em uma geração bem-sucedida, mesmo se a resposta inteira normalmente levar poucos milissegundos.

O teste não abre a interface e não mede a velocidade do modelo. Para comparar duas versões na interface, mantenha o modelo, a configuração e a entrada iguais. Em uma conversa descartável, meça separadamente **Enviar → primeiro texto visível** e **Enviar → resposta completa**. Use a mesma camada de observação nos dois lados; não conte o rótulo de atividade como texto. Alterne qual versão roda primeiro, separe partidas frias de repetições aquecidas e registre respostas incorretas ou interrompidas além dos tempos.

[Confira os controles da sua sonda de streaming](diagnostico-streaming.md).

[Voltar ao guia de compilação](../README.md#compilar-no-windows)
