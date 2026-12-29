// Main queue only, except the audio tap which owns just its request.
#import <math.h>
#import <CoreAudio/CoreAudio.h>
#import <Speech/Speech.h>
#import <AVFoundation/AVFoundation.h>

// The tap keeps running across recognizer limits. Hand the next request
// the new buffers while the old one finalizes its last partial.
// A wired headphone unplug can change the data source without changing
// the device ID. Check both, including when the mic is muted.
static uint64_t outputRoute(void) {
    AudioDeviceID device = kAudioObjectUnknown;
    UInt32 size = sizeof(device);
    AudioObjectPropertyAddress key = {
        kAudioHardwarePropertyDefaultOutputDevice, kAudioObjectPropertyScopeGlobal, 0
    };
    if (AudioObjectGetPropertyData(kAudioObjectSystemObject, &key, 0, NULL, &size, &device)) return 0;
    if (!device) return 0;
    UInt32 port = 0;
    key.mSelector = kAudioDevicePropertyDataSource;
    key.mScope = kAudioDevicePropertyScopeOutput;
    size = sizeof(port);
    if (AudioObjectGetPropertyData(device, &key, 0, NULL, &size, &port)) {
        if (AudioObjectHasProperty(device, &key)) return 0;
        port = 0;
    }
    return ((uint64_t)device << 32) | port;
}

static UInt32 transportOf(AudioDeviceID device) {
    UInt32 value = 0, size = sizeof(value);
    AudioObjectPropertyAddress key = { kAudioDevicePropertyTransportType, kAudioObjectPropertyScopeGlobal, 0 };
    if (!device || AudioObjectGetPropertyData(device, &key, 0, NULL, &size, &value)) return 0;
    return value;
}

static BOOL bluetooth(UInt32 transport) {
    return transport == kAudioDeviceTransportTypeBluetooth || transport == kAudioDeviceTransportTypeBluetoothLE;
}

// Only the same Bluetooth device may change profiles during microphone startup.
int SBVoiceRouteAllowed(uint64_t route, uint64_t currentRoute, int starting, UInt32 transport) {
    return route && currentRoute && (route == currentRoute ||
        (starting && (route >> 32) == (currentRoute >> 32) && bluetooth(transport)));
}

static BOOL revision(NSString *event) {
    return [event hasPrefix:@"R"] || [event isEqualToString:@"B"] || [event hasPrefix:@"H"];
}

@interface SBVoiceInput : NSObject
@property(atomic) BOOL received;
@property(atomic) double echoFloor;
@property(atomic) double onset;
@property(atomic) BOOL playing;
@property(atomic) BOOL changed;
@property(atomic, strong) SFSpeechAudioBufferRecognitionRequest *sink;
@end
@implementation SBVoiceInput
@end

@interface SBLocalVoice : NSObject <AVSpeechSynthesizerDelegate>
@end

Class SBVoiceClass(void) { return SBLocalVoice.class; }

@implementation SBLocalVoice
static NSUInteger turn, generation;
static uint64_t route;
static BOOL startingBluetooth;
static NSTimeInterval settleUntil;
static SBVoiceInput *source;
static BOOL rotating, ducked;
static NSTimeInterval requestStarted;
static NSMutableArray<NSString *> *events;
static AVAudioPlayer *cue;
static NSString *state, *paused;
static SFSpeechRecognizer *recognizer;
static SFSpeechAudioBufferRecognitionRequest *request;
static SFSpeechRecognitionTask *task;
static AVAudioEngine *engine;
static BOOL tapped;
static id observer;
static AudioDeviceID inputDevice;
static AudioDeviceID defaultInput(void) {
    AudioDeviceID device = kAudioObjectUnknown;
    UInt32 size = sizeof(device);
    AudioObjectPropertyAddress key = {
        kAudioHardwarePropertyDefaultInputDevice, kAudioObjectPropertyScopeGlobal, 0
    };
    if (AudioObjectGetPropertyData(kAudioObjectSystemObject, &key, 0, NULL, &size, &device)) return 0;
    return device;
}
static AVSpeechSynthesizer *speaker;
static SBLocalVoice *delegate;

+ (void)quiet {
    if (observer) [NSNotificationCenter.defaultCenter removeObserver:observer];
    observer = nil;
    @synchronized (source) { source.sink = nil; }
    source = nil;
    @try {
        [engine stop];
        if (tapped) [engine.inputNode removeTapOnBus:0];
    } @catch (NSException *exception) { /* Discard the invalidated engine below. */ }
    tapped = NO;
    if (!rotating) [request endAudio];
    rotating = NO;
    engine = nil;
    request = nil;
}

+ (void)stop {
    paused = nil;
    route = 0;
    startingBluetooth = NO;
    [cue stop];
    ++turn;
    [self quiet];
    [task cancel];
    task = nil;
    recognizer = nil;
    source.playing = NO;
    ducked = NO;
    speaker.delegate = nil;
    [speaker stopSpeakingAtBoundary:AVSpeechBoundaryImmediate];
    speaker = nil;
    delegate = nil;
    [events removeAllObjects];
    state = nil;
}

+ (void)emit:(NSString *)value {
    if (!events) events = [NSMutableArray array];
    [events addObject:value];
}

+ (void)finish:(NSString *)value {
    // A final revision may be queued in front of a route or recognition error.
    NSArray *heard = [events copy];
    [self stop];
    for (NSString *event in heard) {
        if (revision(event)) [self emit:event];
    }
    // A mute or question may drain the queue before the next regular poll.
    paused = value;
}

+ (void)begin {
    [self stop];
    route = outputRoute();
    if (!route) [self finish:@"ECheck your audio output and press Resume."];
}

+ (BOOL)checkOutput {
    if (paused) return NO;
    if (SBVoiceRouteAllowed(route, outputRoute(), 0, 0)) return YES;
    [self finish:@"EThe audio output changed. Check your headphones and press Resume."];
    return NO;
}

+ (const char *)poll {
    BOOL settling = NO;
    uint64_t currentRoute = route ? outputRoute() : 0;
    if (route && route != currentRoute) {
        if (SBVoiceRouteAllowed(route, currentRoute, startingBluetooth && !speaker,
                                transportOf((AudioDeviceID)(currentRoute >> 32)))) {
            route = currentRoute;
        } else if (startingBluetooth && !speaker && NSProcessInfo.processInfo.systemUptime < settleUntil) {
            settling = YES;
        } else {
            [self finish:@"EThe audio output changed. Check your headphones and press Resume."];
        }
    }
    // Deliver completed words before an input restart clears its queue.
    // Withhold readiness and voice activity while Bluetooth settles.
    if (settling || [events.firstObject hasPrefix:@"T"]) {
        NSUInteger at = [events indexOfObjectPassingTest:^BOOL(NSString *event, NSUInteger i, BOOL *stop) {
            return revision(event);
        }];
        if (at < events.count) {
            state = events[at];
            [events removeObjectAtIndex:at];
            return state.UTF8String;
        }
        if (settling) return NULL;
    }
    if (!events.count && source) {
        if (!engine.running || source.changed || (inputDevice && inputDevice != defaultInput())) return "T1";
        if (source.received) {
            source.received = NO;
            startingBluetooth = NO;
            return "A";
        }
    }
    if (!events.count) return paused.UTF8String;
    state = events.firstObject;
    [events removeObjectAtIndex:0];
    return state.UTF8String;
}

+ (void)cue:(const void *)bytes length:(NSUInteger)count {
    NSData *data = [NSData dataWithBytes:bytes length:count];
    cue = [[AVAudioPlayer alloc] initWithData:data error:NULL];
    [cue play];
}

+ (void)hush {
    source.playing = NO;
    ducked = NO;
    speaker.delegate = nil;
    [speaker stopSpeakingAtBoundary:AVSpeechBoundaryImmediate];
    speaker = nil;
    delegate = nil;
    NSIndexSet *old = [events indexesOfObjectsPassingTest:^BOOL(NSString *s, NSUInteger i, BOOL *stop) {
        return [s hasPrefix:@"H"] || [s isEqualToString:@"D"];
    }];
    if (old.count) [events removeObjectsAtIndexes:old];
}

// AVSpeechSynthesizer cannot change volume on an utterance in flight.
// Briefly pause at voice onset. Resume on noise, cancel on real words.
+ (void)learnEcho {
    source.echoFloor = fmin(0.03, fmax(source.echoFloor, source.onset));
}

+ (void)duck {
    if (speaker.isSpeaking && !ducked)
        ducked = [speaker pauseSpeakingAtBoundary:AVSpeechBoundaryImmediate];
}

+ (void)restore {
    if (ducked && [self checkOutput]) [speaker continueSpeaking];
    ducked = NO;
}

+ (void)mute {
    [self restore];
    if (paused) return;
    startingBluetooth = NO;
    ++turn;
    [self quiet];
    [task cancel];
    task = nil;
    recognizer = nil;
    NSIndexSet *old = [events indexesOfObjectsPassingTest:^BOOL(NSString *s, NSUInteger i, BOOL *stop) {
        return [s hasPrefix:@"T"] || [s isEqualToString:@"C"] || [s isEqualToString:@"B"] || [s isEqualToString:@"V"] || [s hasPrefix:@"R"] || [s hasPrefix:@"P"] || [s isEqualToString:@"L"] || [s isEqualToString:@"F"];
    }];
    if (old.count) [events removeObjectsAtIndexes:old];
}

+ (void)seal {
    // P may still be in the queue. Rust will repeat the seal after B.
    if (rotating || !source) return;
    [self quiet];
    [task finish];
}

+ (SFSpeechAudioBufferRecognitionRequest *)localRequest API_AVAILABLE(macos(10.15)) {
    SFSpeechAudioBufferRecognitionRequest *next = [SFSpeechAudioBufferRecognitionRequest new];
    next.requiresOnDeviceRecognition = YES;
    next.shouldReportPartialResults = YES;
    return next;
}

+ (void)transcribe API_AVAILABLE(macos(10.15)) {
    NSUInteger current = turn, part = ++generation;
    requestStarted = NSProcessInfo.processInfo.systemUptime;
    task = [recognizer recognitionTaskWithRequest:request resultHandler:^(SFSpeechRecognitionResult *r, NSError *error) {
        dispatch_async(dispatch_get_main_queue(), ^{
            if (turn != current || generation != part) return;
            NSString *text = r.bestTranscription.formattedString;
            if (text.length) [self emit:[@"R" stringByAppendingString:text]];
            if (!error && !r.isFinal) return;
            task = nil;
            if (error && error.code != 1110) {
                [self emit:[NSString stringWithFormat:@"T%ld", (long)error.code]];
            } else if (source) {
                if (!rotating) {
                    if (NSProcessInfo.processInfo.systemUptime - requestStarted < 1 && !text.length) {
                        [self emit:@"T7"];
                        return;
                    }
                    SFSpeechAudioBufferRecognitionRequest *next = [self localRequest];
                    @synchronized (source) { source.sink = next; }
                }
                rotating = NO;
                request = source.sink;
                [self emit:@"B"];
                [self transcribe];

            } else {
                ++turn;
                [self quiet];
                [self emit:@"F"];
            }
        });
    }];
    dispatch_after(dispatch_time(DISPATCH_TIME_NOW, 50 * NSEC_PER_SEC), dispatch_get_main_queue(), ^{
        if (turn != current || generation != part || !source) return;
        rotating = YES;
        SFSpeechAudioBufferRecognitionRequest *next = [self localRequest];
        // An atomic getter alone lets an in-flight append land after endAudio.
        @synchronized (source) { source.sink = next; }
        [self emit:@"P"];
        [request endAudio];
        [task finish];
    });
}

+ (void)record {
    if (@available(macOS 10.15, *)) {
        recognizer = [[SFSpeechRecognizer alloc] initWithLocale:[NSLocale localeWithLocaleIdentifier:@"en-US"]];
        if (!recognizer.supportsOnDeviceRecognition || !recognizer.available) {
            [self finish:@"EOn-device English speech recognition is unavailable. You can still type."];
            return;
        }
        NSUInteger current = turn;
        @try {
            inputDevice = defaultInput();
            if (!inputDevice) {
                [self emit:@"T1"];
                return;
            }
            engine = [AVAudioEngine new];
            AVAudioInputNode *input = engine.inputNode;
            // Use the system echo canceller when the audio route supports it.
            if ([input setVoiceProcessingEnabled:YES error:NULL]) [self emit:@"C"];
            AVAudioFormat *format = [input outputFormatForBus:0];
            AVAudioFormat *hardware = [input inputFormatForBus:0];
            if (!format.channelCount || !isfinite(format.sampleRate) || format.sampleRate <= 0 ||
                !hardware.channelCount || !isfinite(hardware.sampleRate) || hardware.sampleRate <= 0) {
                [self emit:@"T2"];
                return;
            }
            UInt32 transport = transportOf(inputDevice);
            int kind = transport == kAudioDeviceTransportTypeBuiltIn ? 1 :
                bluetooth(transport) ? 2 :
                transport == kAudioDeviceTransportTypeUSB ? 3 : 0;
            [self emit:[NSString stringWithFormat:@"I%.0f %u %d", format.sampleRate, (unsigned)format.channelCount, kind]];
            request = [self localRequest];
            source = [SBVoiceInput new];
            source.sink = request;
            SBVoiceInput *capture = source;
            __block double floorLevel = 0.001, elapsed = 0;
            [input installTapOnBus:0 bufferSize:1024 format:nil block:^(AVAudioPCMBuffer *buffer, AVAudioTime *time) {
                if (!buffer.frameLength || capture.changed) return;
                AVAudioFormat *actual = buffer.format;
                if (actual.sampleRate != format.sampleRate || actual.channelCount != format.channelCount ||
                    actual.commonFormat != format.commonFormat || actual.interleaved != format.interleaved) {
                    capture.changed = YES;
                    return;
                }
                @synchronized (capture) {
                    @try { [capture.sink appendAudioPCMBuffer:buffer]; }
                    @catch (NSException *exception) { capture.changed = YES; return; }
                }
                capture.received = YES;
                if (!buffer.floatChannelData || !buffer.frameLength) return;
                const float *samples = buffer.floatChannelData[0];
                double sum = 0;
                for (NSUInteger n = 0; n < buffer.frameLength; ++n) sum += samples[n * buffer.stride] * samples[n * buffer.stride];
                double level = sqrt(sum / buffer.frameLength);
                double seconds = buffer.frameLength / buffer.format.sampleRate;
                elapsed += seconds;
                floorLevel += (level - floorLevel) * fmin(1, seconds * (level < floorLevel ? 6 : 0.45));
                double threshold = fmax(0.003, floorLevel * 1.5);
                if (capture.playing) threshold = fmax(threshold, capture.echoFloor * 1.2);
                if (level > threshold && elapsed > 0.08) {
                    capture.onset = level;
                    elapsed = 0;
                    dispatch_async(dispatch_get_main_queue(), ^{
                        if (turn == current && source == capture) [self emit:@"V"];
                    });
                }
            }];
            tapped = YES;
            [engine prepare];
            NSError *failure = nil;
            settleUntil = NSProcessInfo.processInfo.systemUptime + 1.5;
            if (![engine startAndReturnError:&failure]) {
                [self emit:[NSString stringWithFormat:@"T%ld", (long)failure.code]];
                return;
            }
            observer = [NSNotificationCenter.defaultCenter addObserverForName:AVAudioEngineConfigurationChangeNotification
                object:engine queue:nil usingBlock:^(NSNotification *note) {
                    dispatch_async(dispatch_get_main_queue(), ^{
                        if (turn == current && source == capture && !engine.running) capture.changed = YES;
                    });
                }];
            [self transcribe];
        } @catch (NSException *exception) {
            [self emit:@"T3"];
        }
    } else {
        [self finish:@"EThis Mac can’t recognize speech on device. You can still type."];
    }
}

+ (void)listen {
    [self mute];
    if (paused) return;
    startingBluetooth = !speaker && bluetooth(transportOf((AudioDeviceID)(route >> 32)));
    settleUntil = 0;
    NSUInteger current = turn;
    [AVCaptureDevice requestAccessForMediaType:AVMediaTypeAudio completionHandler:^(BOOL ok) {
        dispatch_async(dispatch_get_main_queue(), ^{
            if (turn != current) return;
            if (!ok) {
                [self finish:@"EAllow microphone access in System Settings or type instead."];
                return;
            }
            [SFSpeechRecognizer requestAuthorization:^(SFSpeechRecognizerAuthorizationStatus status) {
                dispatch_async(dispatch_get_main_queue(), ^{
                    if (turn != current) return;
                    if (![self checkOutput]) return;
                    if (status == SFSpeechRecognizerAuthorizationStatusAuthorized) [self record];
                    else [self finish:@"EAllow speech recognition in System Settings or type instead."];
                });
            }];
        });
    }];
}

+ (void)speak:(const char *)utf8 slower:(int)slower {
    [self hush];
    startingBluetooth = NO;
    if (![self checkOutput]) return;
    AVSpeechSynthesisVoice *voice = [AVSpeechSynthesisVoice voiceWithLanguage:@"en-US"];
    if (!voice) {
        [self finish:@"ENo English voice is available. You can still type."];
        return;
    }
    AVSpeechUtterance *line = [AVSpeechUtterance speechUtteranceWithString:[NSString stringWithUTF8String:utf8]];
    line.voice = voice;
    if (slower) line.rate = AVSpeechUtteranceDefaultSpeechRate * 0.8f;
    delegate = [SBLocalVoice new];
    speaker = [AVSpeechSynthesizer new];
    speaker.delegate = delegate;
    source.playing = YES;
    [speaker speakUtterance:line];
}

- (void)speechSynthesizer:(AVSpeechSynthesizer *)s willSpeakRangeOfSpeechString:(NSRange)range utterance:(AVSpeechUtterance *)u {
    dispatch_async(dispatch_get_main_queue(), ^{
        // The next word has not played yet. Report only the completed prefix.
        if (s == speaker && range.location <= u.speechString.length)
            [SBLocalVoice emit:[@"H" stringByAppendingString:[u.speechString substringToIndex:range.location]]];
    });
}

- (void)speechSynthesizer:(AVSpeechSynthesizer *)s didCancelSpeechUtterance:(AVSpeechUtterance *)u {
    dispatch_async(dispatch_get_main_queue(), ^{
        if (s == speaker) [SBLocalVoice finish:@"EPlayback stopped. Press Resume to try again."];
    });
}

- (void)speechSynthesizer:(AVSpeechSynthesizer *)s didFinishSpeechUtterance:(AVSpeechUtterance *)u {
    dispatch_async(dispatch_get_main_queue(), ^{
        if (s == speaker) {
            source.playing = NO;
            [SBLocalVoice emit:@"D"];
        }
    });
}
@end
