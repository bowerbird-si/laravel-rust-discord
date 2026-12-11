<?php

declare(strict_types=1);

/**
 * Generates conformance/fixtures/*.json from laravel-notification-channels/discord 1.8.0.
 *
 * Uses a Guzzle MockHandler and an in-memory WebSocket double; never touches the network.
 * Uses synthetic bot tokens and synthetic Discord snowflake IDs only.
 */

use GuzzleHttp\Client as HttpClient;
use GuzzleHttp\Exception\ConnectException;
use GuzzleHttp\Handler\MockHandler;
use GuzzleHttp\HandlerStack;
use GuzzleHttp\Middleware;
use GuzzleHttp\Psr7\Request;
use GuzzleHttp\Psr7\Response;
use Illuminate\Notifications\Notifiable;
use Illuminate\Notifications\Notification;
use NotificationChannels\Discord\Commands\SetupCommand;
use NotificationChannels\Discord\Discord;
use NotificationChannels\Discord\DiscordChannel;
use NotificationChannels\Discord\DiscordMessage;
use NotificationChannels\Discord\Exceptions\CouldNotSendNotification;

require __DIR__.'/vendor/autoload.php';

const SYNTHETIC_TOKEN = 'SYNTHETIC-DISCORD-BOT-TOKEN';
const SYNTHETIC_CHANNEL_ID = '123456789012345678';
const SYNTHETIC_LEADING_ZERO_CHANNEL_ID = '0123456789';
const SYNTHETIC_USER_ID = '987654321098765432';
const SYNTHETIC_DM_CHANNEL_ID = '111222333444555666';
const SYNTHETIC_MESSAGE_ID = '100000000000000001';

/**
 * @param  list<Response|\Throwable>  $responses
 * @return array{http: HttpClient, discord: Discord, history: array<int, array<string, mixed>>}
 */
function makeMockDiscord(array $responses, string $token = SYNTHETIC_TOKEN): array
{
    $history = [];
    $mock = new MockHandler($responses);
    $stack = HandlerStack::create($mock);
    $stack->push(Middleware::history($history));
    $http = new HttpClient(['handler' => $stack]);
    $discord = new Discord($http, $token);

    return ['http' => $http, 'discord' => $discord, 'history' => &$history];
}

/**
 * @param  array<string, mixed>  $transaction
 * @return array<string, mixed>
 */
function normalizeTransaction(array $transaction): array
{
    /** @var Request $request */
    $request = $transaction['request'];
    $rawBody = (string) $request->getBody();
    $decoded = $rawBody === '' ? null : json_decode($rawBody, true);

    $headers = [];
    if ($request->hasHeader('Authorization')) {
        $headers['authorization'] = $request->getHeaderLine('Authorization');
    }
    if ($request->hasHeader('Content-Type')) {
        $headers['content-type'] = $request->getHeaderLine('Content-Type');
    }
    ksort($headers);

    return [
        'method' => $request->getMethod(),
        'url' => (string) $request->getUri(),
        'headers' => $headers === [] ? new stdClass : $headers,
        'json' => $decoded,
    ];
}

/**
 * @param  callable(): mixed  $fn
 * @return array<string, mixed>
 */
function captureOutcome(callable $fn): array
{
    try {
        $value = $fn();

        return [
            'ok' => true,
            'result' => $value,
        ];
    } catch (CouldNotSendNotification $e) {
        return [
            'ok' => false,
            'exception' => CouldNotSendNotification::class,
            'code' => $e->getCode(),
            'message' => $e->getMessage(),
        ];
    }
}

/**
 * Sends a DiscordMessage through DiscordChannel against a MockHandler to capture
 * PHP's exact wire payload assembly.
 *
 * @return array<string, mixed>
 */
function captureMessagePayload(DiscordMessage $message, string $channelId = SYNTHETIC_CHANNEL_ID): array
{
    $mock = makeMockDiscord([
        new Response(200, ['Content-Type' => 'application/json'], json_encode([
            'id' => SYNTHETIC_MESSAGE_ID,
            'channel_id' => $channelId,
            'content' => $message->body,
        ], JSON_THROW_ON_ERROR)),
    ]);

    $notifiable = new class($channelId)
    {
        use Notifiable;

        public function __construct(private string $channel) {}

        public function routeNotificationForDiscord(): string
        {
            return $this->channel;
        }
    };

    $notification = new class($message) extends Notification
    {
        public function __construct(private DiscordMessage $msg) {}

        public function toDiscord(mixed $notifiable): DiscordMessage
        {
            return $this->msg;
        }
    };

    $channel = new DiscordChannel($mock['discord']);
    $channel->send($notifiable, $notification);
    $tx = normalizeTransaction($mock['history'][0]);

    return [
        'body' => $message->body,
        'embed' => $message->embed,
        'components' => $message->components,
        'payload' => $tx['json'],
    ];
}

/**
 * In-memory WebSocket double matching textalk/websocket Client send/receive signatures.
 */
final class FakeWebSocket
{
    /** @var list<string> */
    public array $sent = [];

    public function __construct(
        public string $gatewayUrl,
        private string $nextReply,
    ) {}

    public function send(string $payload): void
    {
        $this->sent[] = $payload;
    }

    public function receive(): string
    {
        return $this->nextReply;
    }
}

/**
 * Deterministic SetupCommand harness that records prompts, messages, and WebSocket I/O.
 */
final class HarnessSetupCommand extends SetupCommand
{
    /** @var list<array{type: string, question: string, default?: bool, answer: mixed}> */
    public array $prompts = [];

    /** @var list<array{level: string, text: string}> */
    public array $messages = [];

    /** @var list<FakeWebSocket> */
    public array $sockets = [];

    /** @var list<bool> */
    private array $confirmAnswers;

    /** @var list<string> */
    private array $askAnswers;

    private string $socketReply;

    /**
     * @param  list<bool>  $confirmAnswers
     * @param  list<string>  $askAnswers
     */
    public function __construct(
        HttpClient $guzzle,
        ?string $token,
        array $confirmAnswers = [],
        array $askAnswers = [],
        string $socketReply = '{"op":10,"d":{"heartbeat_interval":41250}}',
    ) {
        parent::__construct($guzzle, $token);
        $this->confirmAnswers = $confirmAnswers;
        $this->askAnswers = $askAnswers;
        $this->socketReply = $socketReply;
    }

    public function confirm($question, $default = false): bool
    {
        $answer = array_shift($this->confirmAnswers);
        $resolved = $answer ?? (bool) $default;
        $this->prompts[] = [
            'type' => 'confirm',
            'question' => (string) $question,
            'default' => (bool) $default,
            'answer' => $resolved,
        ];

        return $resolved;
    }

    public function ask($question, $default = null): string
    {
        $answer = array_shift($this->askAnswers);
        $resolved = $answer ?? (string) $default;
        $this->prompts[] = [
            'type' => 'ask',
            'question' => (string) $question,
            'answer' => $resolved,
        ];

        return $resolved;
    }

    public function warn($string, $verbosity = null): void
    {
        $this->messages[] = ['level' => 'warn', 'text' => (string) $string];
    }

    public function info($string, $verbosity = null): void
    {
        $this->messages[] = ['level' => 'info', 'text' => (string) $string];
    }

    public function error($string, $verbosity = null): void
    {
        $this->messages[] = ['level' => 'error', 'text' => (string) $string];
    }

    public function getSocket($gateway): FakeWebSocket
    {
        $socket = new FakeWebSocket((string) $gateway, $this->socketReply);
        $this->sockets[] = $socket;

        return $socket;
    }
}

// =============================================================================
// 1. Message builder cases (message.json)
// =============================================================================

$messageCases = [];

$messageCases[] = [
    'id' => 'message:create:default',
    'out' => captureMessagePayload(DiscordMessage::create()),
];

$sampleEmbed = [
    'title' => 'Object Title',
    'url' => 'https://discord.com',
];

$sampleComponents = [
    [
        'type' => 1,
        'components' => [
            [
                'type' => 2,
                'label' => 'Test',
                'style' => 1,
                'custom_id' => 'primary',
            ],
        ],
    ],
];

$messageCases[] = [
    'id' => 'message:create:args',
    'out' => captureMessagePayload(DiscordMessage::create('Hello, Discord!', $sampleEmbed, $sampleComponents)),
];

$messageCases[] = [
    'id' => 'message:body:plain',
    'out' => captureMessagePayload((new DiscordMessage)->body('Hello, Discord!')),
];

$messageCases[] = [
    'id' => 'message:body:markdown-and-unicode',
    'out' => captureMessagePayload(
        DiscordMessage::create()->body("Deployed **v1.0** — 日本語 🚀\nLine 2")
    ),
];

$messageCases[] = [
    'id' => 'message:body:overwrite',
    'out' => captureMessagePayload(DiscordMessage::create('first')->body('second')),
];

$richEmbed = [
    'title' => 'Deployment Complete',
    'description' => 'Release `v1.0.0` is live.',
    'url' => 'https://example.com/releases/v1.0.0',
    'color' => 5814783,
    'fields' => [
        [
            'name' => 'Environment',
            'value' => 'staging',
            'inline' => true,
        ],
        [
            'name' => 'Commit',
            'value' => 'abc1234',
            'inline' => true,
        ],
    ],
];

$messageCases[] = [
    'id' => 'message:embed:single',
    'out' => captureMessagePayload(DiscordMessage::create('Alert')->embed($richEmbed)),
];

$messageCases[] = [
    'id' => 'message:embed:only-empty-body',
    'out' => captureMessagePayload(DiscordMessage::create()->embed(['title' => 'Embed only'])),
];

$messageCases[] = [
    'id' => 'message:embed:empty-omitted',
    'out' => captureMessagePayload(DiscordMessage::create('Plain')->embed([])),
];

$messageCases[] = [
    'id' => 'message:embed:overwrite',
    'out' => captureMessagePayload(
        DiscordMessage::create('Updated')
            ->embed(['title' => 'First'])
            ->embed(['title' => 'Second'])
    ),
];

$messageCases[] = [
    'id' => 'message:components:action-row-button',
    'out' => captureMessagePayload(DiscordMessage::create('Choose')->components($sampleComponents)),
];

$messageCases[] = [
    'id' => 'message:components:empty-omitted',
    'out' => captureMessagePayload(DiscordMessage::create('Plain')->components([])),
];

$messageCases[] = [
    'id' => 'message:full:body-embed-components',
    'out' => captureMessagePayload(
        (new DiscordMessage)
            ->body('Hello, Discord!')
            ->embed($sampleEmbed)
            ->components($sampleComponents)
    ),
];

// =============================================================================
// 2. REST client cases (client.json)
// =============================================================================

$clientCases = [];

// 2.1 send basic
$m = makeMockDiscord([
    new Response(200, ['Content-Type' => 'application/json'], json_encode([
        'id' => SYNTHETIC_MESSAGE_ID,
        'channel_id' => SYNTHETIC_CHANNEL_ID,
        'content' => 'Hello, Discord!',
    ], JSON_THROW_ON_ERROR)),
]);
$res = captureOutcome(fn () => $m['discord']->send(SYNTHETIC_CHANNEL_ID, ['content' => 'Hello, Discord!']));
$clientCases[] = [
    'id' => 'client:send:basic',
    'request' => normalizeTransaction($m['history'][0]),
    'outcome' => $res,
];

// 2.2 send leading-zero channel ID (matches upstream DiscordChannelTest)
$m = makeMockDiscord([
    new Response(200, ['Content-Type' => 'application/json'], json_encode([
        'id' => SYNTHETIC_MESSAGE_ID,
        'channel_id' => SYNTHETIC_LEADING_ZERO_CHANNEL_ID,
        'content' => 'Hello',
    ], JSON_THROW_ON_ERROR)),
]);
$res = captureOutcome(fn () => $m['discord']->send(SYNTHETIC_LEADING_ZERO_CHANNEL_ID, ['content' => 'Hello']));
$clientCases[] = [
    'id' => 'client:send:leading-zero-channel',
    'request' => normalizeTransaction($m['history'][0]),
    'outcome' => $res,
];

// 2.3 send with embed and components
$fullData = [
    'content' => 'Hello, Discord!',
    'embeds' => [$sampleEmbed],
    'components' => $sampleComponents,
];
$m = makeMockDiscord([
    new Response(200, ['Content-Type' => 'application/json'], json_encode([
        'id' => SYNTHETIC_MESSAGE_ID,
        'channel_id' => SYNTHETIC_CHANNEL_ID,
        'content' => 'Hello, Discord!',
    ], JSON_THROW_ON_ERROR)),
]);
$res = captureOutcome(fn () => $m['discord']->send(SYNTHETIC_CHANNEL_ID, $fullData));
$clientCases[] = [
    'id' => 'client:send:embed-and-components',
    'request' => normalizeTransaction($m['history'][0]),
    'outcome' => $res,
];

// 2.4 getPrivateChannel
$m = makeMockDiscord([
    new Response(200, ['Content-Type' => 'application/json'], json_encode([
        'id' => SYNTHETIC_DM_CHANNEL_ID,
        'type' => 1,
    ], JSON_THROW_ON_ERROR)),
]);
$res = captureOutcome(fn () => $m['discord']->getPrivateChannel(SYNTHETIC_USER_ID));
$clientCases[] = [
    'id' => 'client:private-channel:create',
    'request' => normalizeTransaction($m['history'][0]),
    'outcome' => $res,
];

// 2.5 HTTP 404 with JSON message
$m = makeMockDiscord([
    new Response(404, ['Content-Type' => 'application/json'], json_encode([
        'message' => 'Unknown Channel',
        'code' => 10003,
    ], JSON_THROW_ON_ERROR)),
]);
$res = captureOutcome(fn () => $m['discord']->send(SYNTHETIC_CHANNEL_ID, ['content' => 'a message']));
$clientCases[] = [
    'id' => 'client:error:http-404-with-message',
    'request' => normalizeTransaction($m['history'][0]),
    'outcome' => $res,
];

// 2.6 HTTP 401 unauthorized
$m = makeMockDiscord([
    new Response(401, ['Content-Type' => 'application/json'], json_encode([
        'message' => '401: Unauthorized',
        'code' => 0,
    ], JSON_THROW_ON_ERROR)),
]);
$res = captureOutcome(fn () => $m['discord']->send(SYNTHETIC_CHANNEL_ID, ['content' => 'a message']));
$clientCases[] = [
    'id' => 'client:error:http-401-unauthorized',
    'request' => normalizeTransaction($m['history'][0]),
    'outcome' => $res,
];

// 2.7 HTTP 429 rate limited
$m = makeMockDiscord([
    new Response(429, ['Content-Type' => 'application/json', 'Retry-After' => '5'], json_encode([
        'message' => 'You are being rate limited.',
        'retry_after' => 5.0,
        'global' => false,
    ], JSON_THROW_ON_ERROR)),
]);
$res = captureOutcome(fn () => $m['discord']->send(SYNTHETIC_CHANNEL_ID, ['content' => 'a message']));
$clientCases[] = [
    'id' => 'client:error:http-429-rate-limited',
    'request' => normalizeTransaction($m['history'][0]),
    'outcome' => $res,
];

// 2.8 HTTP 500 non-JSON body
$m = makeMockDiscord([
    new Response(500, ['Content-Type' => 'text/plain'], 'Internal Server Error'),
]);
$res = captureOutcome(fn () => $m['discord']->send(SYNTHETIC_CHANNEL_ID, ['content' => 'a message']));
$clientCases[] = [
    'id' => 'client:error:http-500-no-json',
    'request' => normalizeTransaction($m['history'][0]),
    'outcome' => $res,
];

// 2.9 HTTP 400 empty message string
$m = makeMockDiscord([
    new Response(400, ['Content-Type' => 'application/json'], json_encode([
        'message' => '',
    ], JSON_THROW_ON_ERROR)),
]);
$res = captureOutcome(fn () => $m['discord']->send(SYNTHETIC_CHANNEL_ID, ['content' => 'a message']));
$clientCases[] = [
    'id' => 'client:error:http-400-empty-message',
    'request' => normalizeTransaction($m['history'][0]),
    'outcome' => $res,
];

// 2.10 HTTP 200 API error (code > 0)
$m = makeMockDiscord([
    new Response(200, ['Content-Type' => 'application/json'], json_encode([
        'code' => 10003,
        'message' => 'Unknown channel',
    ], JSON_THROW_ON_ERROR)),
]);
$res = captureOutcome(fn () => $m['discord']->send(SYNTHETIC_CHANNEL_ID, ['content' => 'a message']));
$clientCases[] = [
    'id' => 'client:error:api-code-positive',
    'request' => normalizeTransaction($m['history'][0]),
    'outcome' => $res,
];

// 2.10b HTTP 200 API error with numeric string code ("10003")
$m = makeMockDiscord([
    new Response(200, ['Content-Type' => 'application/json'], json_encode([
        'code' => '10003',
        'message' => 'Unknown channel',
    ], JSON_THROW_ON_ERROR)),
]);
$res = captureOutcome(fn () => $m['discord']->send(SYNTHETIC_CHANNEL_ID, ['content' => 'a message']));
$clientCases[] = [
    'id' => 'client:error:api-code-string',
    'request' => normalizeTransaction($m['history'][0]),
    'outcome' => $res,
];

// 2.10c HTTP 200 API error with integral float code (10003.0)
$m = makeMockDiscord([
    new Response(200, ['Content-Type' => 'application/json'], '{"code":10003.0,"message":"Unknown channel"}'),
]);
$res = captureOutcome(fn () => $m['discord']->send(SYNTHETIC_CHANNEL_ID, ['content' => 'a message']));
$clientCases[] = [
    'id' => 'client:error:api-code-float',
    'request' => normalizeTransaction($m['history'][0]),
    'outcome' => $res,
];

// 2.11 HTTP 200 with code == 0 is NOT an API error
$m = makeMockDiscord([
    new Response(200, ['Content-Type' => 'application/json'], json_encode([
        'id' => SYNTHETIC_MESSAGE_ID,
        'code' => 0,
    ], JSON_THROW_ON_ERROR)),
]);
$res = captureOutcome(fn () => $m['discord']->send(SYNTHETIC_CHANNEL_ID, ['content' => 'a message']));
$clientCases[] = [
    'id' => 'client:error:api-code-zero-ok',
    'request' => normalizeTransaction($m['history'][0]),
    'outcome' => $res,
];

// 2.12 Transport ConnectException (no response)
$m = makeMockDiscord([
    new ConnectException(
        'Connection refused',
        new Request('POST', 'https://discord.com/api/channels/'.SYNTHETIC_CHANNEL_ID.'/messages')
    ),
]);
$res = captureOutcome(fn () => $m['discord']->send(SYNTHETIC_CHANNEL_ID, ['content' => 'a message']));
$clientCases[] = [
    'id' => 'client:error:communication-connect',
    'request' => normalizeTransaction($m['history'][0]),
    'outcome' => $res,
];

// 2.13 Unexpected exception
$m = makeMockDiscord([
    new RuntimeException('Unexpected transport failure'),
]);
$res = captureOutcome(fn () => $m['discord']->send(SYNTHETIC_CHANNEL_ID, ['content' => 'a message']));
$clientCases[] = [
    'id' => 'client:error:communication-unexpected',
    'request' => normalizeTransaction($m['history'][0]),
    'outcome' => $res,
];

// =============================================================================
// 3. Channel cases (channel.json)
// =============================================================================

$channelCases = [];

// 3.1 Full message via DiscordChannel
$m = makeMockDiscord([
    new Response(200, ['Content-Type' => 'application/json'], json_encode([
        'id' => SYNTHETIC_MESSAGE_ID,
        'channel_id' => SYNTHETIC_LEADING_ZERO_CHANNEL_ID,
        'content' => 'Hello, Discord!',
    ], JSON_THROW_ON_ERROR)),
]);
$routedNotifiable = new class
{
    use Notifiable;

    public function routeNotificationForDiscord(): string
    {
        return SYNTHETIC_LEADING_ZERO_CHANNEL_ID;
    }
};
$fullNotification = new class($sampleEmbed, $sampleComponents) extends Notification
{
    /**
     * @param  array<string, mixed>  $embed
     * @param  list<array<string, mixed>>  $components
     */
    public function __construct(private array $embed, private array $components) {}

    public function toDiscord(mixed $notifiable): DiscordMessage
    {
        return (new DiscordMessage)
            ->body('Hello, Discord!')
            ->embed($this->embed)
            ->components($this->components);
    }
};
$channel = new DiscordChannel($m['discord']);
$res = captureOutcome(fn () => $channel->send($routedNotifiable, $fullNotification));
$channelCases[] = [
    'id' => 'channel:send:full-message',
    'request_count' => count($m['history']),
    'request' => normalizeTransaction($m['history'][0]),
    'outcome' => $res,
];

// 3.2 Body-only message via DiscordChannel
$m = makeMockDiscord([
    new Response(200, ['Content-Type' => 'application/json'], json_encode([
        'id' => SYNTHETIC_MESSAGE_ID,
        'channel_id' => SYNTHETIC_CHANNEL_ID,
        'content' => 'Plain body',
    ], JSON_THROW_ON_ERROR)),
]);
$routedNotifiable2 = new class
{
    use Notifiable;

    public function routeNotificationForDiscord(): string
    {
        return SYNTHETIC_CHANNEL_ID;
    }
};
$plainNotification = new class extends Notification
{
    public function toDiscord(mixed $notifiable): DiscordMessage
    {
        return DiscordMessage::create('Plain body');
    }
};
$channel = new DiscordChannel($m['discord']);
$res = captureOutcome(fn () => $channel->send($routedNotifiable2, $plainNotification));
$channelCases[] = [
    'id' => 'channel:send:body-only',
    'request_count' => count($m['history']),
    'request' => normalizeTransaction($m['history'][0]),
    'outcome' => $res,
];

// 3.3 Skip when route is null (toDiscord must not be invoked)
$m = makeMockDiscord([]);
$toDiscordCalled = false;
$unroutedNotifiable = new class
{
    use Notifiable;
};
$spyNotification = new class($toDiscordCalled) extends Notification
{
    public function __construct(private bool &$called) {}

    public function toDiscord(mixed $notifiable): DiscordMessage
    {
        $this->called = true;

        return DiscordMessage::create('Should not be built');
    }
};
$channel = new DiscordChannel($m['discord']);
$res = captureOutcome(fn () => $channel->send($unroutedNotifiable, $spyNotification));
$channelCases[] = [
    'id' => 'channel:skip:null-route',
    'request_count' => count($m['history']),
    'to_discord_called' => $toDiscordCalled,
    'outcome' => $res,
];

// 3.4 Skip when route is empty string
$m = makeMockDiscord([]);
$toDiscordCalledEmpty = false;
$emptyRouteNotifiable = new class
{
    use Notifiable;

    public function routeNotificationForDiscord(): string
    {
        return '';
    }
};
$spyNotificationEmpty = new class($toDiscordCalledEmpty) extends Notification
{
    public function __construct(private bool &$called) {}

    public function toDiscord(mixed $notifiable): DiscordMessage
    {
        $this->called = true;

        return DiscordMessage::create('Should not be built');
    }
};
$channel = new DiscordChannel($m['discord']);
$res = captureOutcome(fn () => $channel->send($emptyRouteNotifiable, $spyNotificationEmpty));
$channelCases[] = [
    'id' => 'channel:skip:empty-string-route',
    'request_count' => count($m['history']),
    'to_discord_called' => $toDiscordCalledEmpty,
    'outcome' => $res,
];

// =============================================================================
// 4. SetupCommand & gateway cases (setup.json)
// =============================================================================

$setupCases = [];

// 4.1 getGateway success
$m = makeMockDiscord([
    new Response(200, ['Content-Type' => 'application/json'], json_encode([
        'url' => 'wss://test-gateway.discord.gg',
    ], JSON_THROW_ON_ERROR)),
]);
$cmd = new HarnessSetupCommand($m['http'], SYNTHETIC_TOKEN);
$gw = $cmd->getGateway();
$setupCases[] = [
    'id' => 'setup:gateway:success',
    'request' => normalizeTransaction($m['history'][0]),
    'gateway' => $gw,
    'messages' => $cmd->messages,
];

// 4.2 getGateway fallback on HTTP 404
$m = makeMockDiscord([
    new Response(404, ['Content-Type' => 'application/json'], json_encode([
        'message' => 'Not found',
    ], JSON_THROW_ON_ERROR)),
]);
$cmd = new HarnessSetupCommand($m['http'], SYNTHETIC_TOKEN);
$gw = $cmd->getGateway();
$setupCases[] = [
    'id' => 'setup:gateway:fallback-http-error',
    'request' => normalizeTransaction($m['history'][0]),
    'gateway' => $gw,
    'messages' => $cmd->messages,
];

// 4.3 getGateway fallback when JSON omits url
$m = makeMockDiscord([
    new Response(200, ['Content-Type' => 'application/json'], '{}'),
]);
$cmd = new HarnessSetupCommand($m['http'], SYNTHETIC_TOKEN);
$gw = $cmd->getGateway();
$setupCases[] = [
    'id' => 'setup:gateway:fallback-missing-url',
    'request' => normalizeTransaction($m['history'][0]),
    'gateway' => $gw,
    'messages' => $cmd->messages,
];

// 4.4 missing token exits -1
$m = makeMockDiscord([]);
$cmd = new HarnessSetupCommand($m['http'], null);
$exit = $cmd->handle();
$setupCases[] = [
    'id' => 'setup:missing-token',
    'exit_code' => $exit,
    'messages' => $cmd->messages,
    'request_count' => count($m['history']),
    'socket_count' => count($cmd->sockets),
];

// 4.5 invite flow declined at Continue?
$m = makeMockDiscord([]);
$cmd = new HarnessSetupCommand(
    $m['http'],
    SYNTHETIC_TOKEN,
    confirmAnswers: [false, false],
    askAnswers: [SYNTHETIC_USER_ID],
);
$exit = $cmd->handle();
$setupCases[] = [
    'id' => 'setup:invite-decline',
    'exit_code' => $exit,
    'prompts' => $cmd->prompts,
    'messages' => $cmd->messages,
    'request_count' => count($m['history']),
    'socket_count' => count($cmd->sockets),
];

// 4.6 full gateway identify success (op 10 Hello)
$m = makeMockDiscord([
    new Response(200, ['Content-Type' => 'application/json'], json_encode([
        'url' => 'wss://gateway.discord.gg',
    ], JSON_THROW_ON_ERROR)),
]);
$cmd = new HarnessSetupCommand(
    $m['http'],
    SYNTHETIC_TOKEN,
    confirmAnswers: [true],
    socketReply: '{"op":10,"d":{"heartbeat_interval":41250}}',
);
$exit = $cmd->handle();
$setupCases[] = [
    'id' => 'setup:identify:success',
    'exit_code' => $exit ?? 0,
    'prompts' => $cmd->prompts,
    'messages' => $cmd->messages,
    'gateway_url' => $cmd->sockets[0]->gatewayUrl,
    'sent_payload' => json_decode($cmd->sockets[0]->sent[0], true, 512, JSON_THROW_ON_ERROR),
];

// 4.7 gateway identify failure (op 4004)
$m = makeMockDiscord([
    new Response(200, ['Content-Type' => 'application/json'], json_encode([
        'url' => 'wss://gateway.discord.gg',
    ], JSON_THROW_ON_ERROR)),
]);
$cmd = new HarnessSetupCommand(
    $m['http'],
    SYNTHETIC_TOKEN,
    confirmAnswers: [false, true],
    askAnswers: [SYNTHETIC_USER_ID],
    socketReply: '{"op":4004}',
);
$exit = $cmd->handle();
$setupCases[] = [
    'id' => 'setup:identify:non-hello-error',
    'exit_code' => $exit,
    'prompts' => $cmd->prompts,
    'messages' => $cmd->messages,
    'gateway_url' => $cmd->sockets[0]->gatewayUrl,
    'sent_payload' => json_decode($cmd->sockets[0]->sent[0], true, 512, JSON_THROW_ON_ERROR),
];

// =============================================================================
// Write fixture files and manifest
// =============================================================================

$fixturesDir = dirname(__DIR__).'/fixtures';
@mkdir($fixturesDir, 0o755, true);

$files = [
    'message.json' => $messageCases,
    'client.json' => $clientCases,
    'channel.json' => $channelCases,
    'setup.json' => $setupCases,
];

$totalCases = 0;
foreach ($files as $filename => $cases) {
    $totalCases += count($cases);
    file_put_contents(
        $fixturesDir.'/'.$filename,
        json_encode(['cases' => $cases], JSON_PRETTY_PRINT | JSON_UNESCAPED_UNICODE | JSON_UNESCAPED_SLASHES)."\n"
    );
}

$lock = json_decode((string) file_get_contents(__DIR__.'/composer.lock'), true, 512, JSON_THROW_ON_ERROR);
$packages = [];
foreach ($lock['packages'] as $pkg) {
    if (in_array($pkg['name'], [
        'guzzlehttp/guzzle',
        'illuminate/console',
        'illuminate/notifications',
        'illuminate/queue',
        'illuminate/support',
        'laravel-notification-channels/discord',
        'textalk/websocket',
    ], true)) {
        $packages[$pkg['name']] = ltrim((string) $pkg['version'], 'v');
    }
}
ksort($packages);

$manifest = [
    'php' => PHP_MAJOR_VERSION.'.'.PHP_MINOR_VERSION,
    'generator' => 'conformance/php/generate.php',
    'packages' => $packages,
    'cases' => $totalCases,
    'files' => array_keys($files),
];
file_put_contents(
    $fixturesDir.'/manifest.json',
    json_encode($manifest, JSON_PRETTY_PRINT | JSON_UNESCAPED_UNICODE | JSON_UNESCAPED_SLASHES)."\n"
);

fwrite(STDOUT, sprintf("Generated %d conformance cases across %d files.\n", $totalCases, count($files)));
