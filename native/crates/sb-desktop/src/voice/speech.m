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
    UInt32 port = 0;
    key.mSelector = kAudioDevicePropertyDataSource;
    key.mScope = kAudioDevicePropertyScopeOutput;
    size = sizeof(port);
    if (AudioObjectGetPropertyData(device, &key, 0, NULL, &size, &port)) port = 0;
    return ((uint64_t)device << 32) | port;
}

@interface SBVoiceInput : NSObject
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
static SBVoiceInput *source;
static BOOL rotating, ducked;
static NSMutableArray<NSString *> *events;
static AVAudioPlayer *cue;
static NSString *state;
static SFSpeechRecognizer *recognizer;
static SFSpeechAudioBufferRecognitionRequest *request;
static SFSpeechRecognitionTask *task;
static AVAudioEngine *engine;
static BOOL tapped;
static id observer;
static AVSpeechSynthesizer *speaker;
static SBLocalVoice *delegate;

+ (void)quiet {
    if (observer) [NSNotificationCenter.defaultCenter removeObserver:observer];
    observer = nil;
    @synchronized (source) { source.sink = nil; }
    source = nil;
    [engine stop];
    if (tapped) [engine.inputNode removeTapOnBus:0];
    tapped = NO;
    if (!rotating) [request endAudio];
    rotating = NO;
    engine = nil;
    request = nil;
}

+ (void)stop {
    route = 0;
    [cue stop];
    ++turn;
    [self quiet];
    [task cancel];
    task = nil;
    recognizer = nil;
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
        if ([event hasPrefix:@"R"] || [event isEqualToString:@"B"]) [self emit:event];
    }
    [self emit:value];
}

+ (const char *)poll {
    if (route && route != outputRoute()) {
        [self finish:@"EThe audio output changed. Check your headphones before starting again."];
    }
    if (!events.count) return NULL;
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
+ (void)duck {
    if (speaker.isSpeaking && !ducked)
        ducked = [speaker pauseSpeakingAtBoundary:AVSpeechBoundaryImmediate];
}

+ (void)restore {
    if (ducked) [speaker continueSpeaking];
    ducked = NO;
}

+ (void)mute {
    [self restore];
    ++turn;
    [self quiet];
    [task cancel];
    task = nil;
    recognizer = nil;
    NSIndexSet *old = [events indexesOfObjectsPassingTest:^BOOL(NSString *s, NSUInteger i, BOOL *stop) {
        return [s isEqualToString:@"B"] || [s isEqualToString:@"V"] || [s hasPrefix:@"R"] || [s hasPrefix:@"P"] || [s isEqualToString:@"L"] || [s isEqualToString:@"F"];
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
    task = [recognizer recognitionTaskWithRequest:request resultHandler:^(SFSpeechRecognitionResult *r, NSError *error) {
        dispatch_async(dispatch_get_main_queue(), ^{
            if (turn != current || generation != part) return;
            NSString *text = r.bestTranscription.formattedString;
            if (text.length) [self emit:[@"R" stringByAppendingString:text]];
            if (!error && !r.isFinal) return;
            task = nil;
            if (error && error.code != 1110) {
                [self finish:@"ESpeech stopped. Check your last words before sending."];
            } else if (rotating && source) {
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
            engine = [AVAudioEngine new];
            AVAudioInputNode *input = engine.inputNode;
            // Use the system echo canceller when the audio route supports it.
            [input setVoiceProcessingEnabled:YES error:NULL];
            AVAudioFormat *format = [input outputFormatForBus:0];
            if (!format.channelCount || !format.sampleRate) {
                [self finish:@"EConnect a microphone and try again."];
                return;
            }
            request = [self localRequest];
            source = [SBVoiceInput new];
            source.sink = request;
            SBVoiceInput *capture = source;
            __block double floorLevel = 0.001, elapsed = 0;
            [input installTapOnBus:0 bufferSize:1024 format:format block:^(AVAudioPCMBuffer *buffer, AVAudioTime *time) {
                @synchronized (capture) { [capture.sink appendAudioPCMBuffer:buffer]; }
                if (!buffer.floatChannelData || !buffer.frameLength) return;
                const float *samples = buffer.floatChannelData[0];
                double sum = 0;
                for (NSUInteger n = 0; n < buffer.frameLength; ++n) sum += samples[n] * samples[n];
                double level = sqrt(sum / buffer.frameLength);
                double seconds = buffer.frameLength / buffer.format.sampleRate;
                elapsed += seconds;
                floorLevel += (level - floorLevel) * fmin(1, seconds * (level < floorLevel ? 6 : 0.45));
                if (level > fmax(0.003, floorLevel * 1.5) && elapsed > 0.08) {
                    elapsed = 0;
                    dispatch_async(dispatch_get_main_queue(), ^{
                        if (turn == current && source == capture) [self emit:@"V"];
                    });
                }
            }];
            tapped = YES;
            [engine prepare];
            if (![engine startAndReturnError:NULL]) {
                [self finish:@"ECheck your microphone and try again."];
                return;
            }
            observer = [NSNotificationCenter.defaultCenter addObserverForName:AVAudioEngineConfigurationChangeNotification
                object:engine queue:NSOperationQueue.mainQueue usingBlock:^(NSNotification *note) {
                    if (turn == current) [self finish:@"EThe microphone changed. Press Talk to use it."];
                }];
            if (!route) route = outputRoute();
            [self transcribe];
            [self emit:@"L"];
        } @catch (NSException *exception) {
            [self finish:@"ECheck your microphone and try again."];
        }
    } else {
        [self finish:@"EThis Mac can’t recognize speech on device. You can still type."];
    }
}

+ (void)listen {
    [self mute];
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
                    if (status == SFSpeechRecognizerAuthorizationStatusAuthorized) [self record];
                    else [self finish:@"EAllow speech recognition in System Settings or type instead."];
                });
            }];
        });
    }];
}

+ (void)speak:(const char *)utf8 {
    [self hush];
    if (!route) route = outputRoute();
    if (!route || route != outputRoute()) {
        [self finish:@"ECheck your audio output before starting again."];
        return;
    }
    AVSpeechSynthesisVoice *voice = [AVSpeechSynthesisVoice voiceWithLanguage:@"en-US"];
    if (!voice) {
        [self finish:@"ENo English voice is available. You can still type."];
        return;
    }
    AVSpeechUtterance *line = [AVSpeechUtterance speechUtteranceWithString:[NSString stringWithUTF8String:utf8]];
    line.voice = voice;
    delegate = [SBLocalVoice new];
    speaker = [AVSpeechSynthesizer new];
    speaker.delegate = delegate;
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
        if (s == speaker) [SBLocalVoice finish:@"EPlayback stopped. Press Talk to start again."];
    });
}

- (void)speechSynthesizer:(AVSpeechSynthesizer *)s didFinishSpeechUtterance:(AVSpeechUtterance *)u {
    dispatch_async(dispatch_get_main_queue(), ^{
        if (s == speaker) [SBLocalVoice emit:@"D"];
    });
}
@end
